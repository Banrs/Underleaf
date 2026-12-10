use std::ffi::{CString, OsStr};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use texlocal_latex::percent_encoded;

use crate::atomic::Flush;
use crate::error::CoreError;
use crate::messages;
use crate::pageimage::{Drawn, Fit};
use crate::process::{self, Processes};
use crate::tex::find_tool;

/// Moves the item to the home trash of the FreeDesktop trash specification, where file managers list it and put it
/// back from. An item on another volume than the home folder is refused, as a volume's own trash isn't used.
pub(crate) fn trash(path: &Path) -> Result<PathBuf, CoreError> {
    let trashed = home_trash().and_then(|trash| trash_in(&trash, path));
    trashed.map_err(|err| CoreError::internal(messages::trash_failed(err)))
}

fn home_trash() -> io::Result<PathBuf> {
    let dir = |key| {
        let dir = std::env::var_os(key).map(PathBuf::from);
        dir.filter(|dir| dir.is_absolute())
    };
    let data = dir("XDG_DATA_HOME").or_else(|| Some(dir("HOME")?.join(".local/share")));
    Ok(data.ok_or(io::ErrorKind::NotFound)?.join("Trash"))
}

fn record(trash: &Path, name: &OsStr) -> PathBuf {
    trash
        .join("info")
        .join(name)
        .with_added_extension("trashinfo")
}

fn trash_in(trash: &Path, path: &Path) -> io::Result<PathBuf> {
    let files = trash.join("files");
    fs::create_dir_all(&files)?;
    fs::create_dir_all(trash.join("info"))?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let from = percent_encoded(path.as_os_str().as_encoded_bytes());
    let (year, month, day, hour, minute, second) =
        super::local_time(SystemTime::now()).unwrap_or_default();
    let date = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    let mut copy = 0;
    loop {
        let mut free = name.to_owned();
        if copy > 0 {
            free.push(format!(".{copy}"));
        }
        copy += 1;
        // Making the record exclusively is how the specification reserves a name in the trash.
        let reserved = record(trash, &free);
        let mut info = match File::create_new(&reserved) {
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            info => info?,
        };
        let to = files.join(&free);
        let moved = write!(info, "[Trash Info]\nPath={from}\nDeletionDate={date}\n")
            .and_then(|()| rename_exclusive(path, &to));
        match moved {
            Ok(()) => return Ok(to),
            Err(err) => {
                let _ = fs::remove_file(reserved);
                if err.kind() != io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
            }
        }
    }
}

/// Whether the item is in the home trash, where `trash` puts it.
pub(crate) fn in_trash(path: &Path) -> bool {
    let files = home_trash().map(|trash| trash.join("files"));
    let (Ok(files), Some(parent)) = (files, path.parent()) else {
        return false;
    };
    let real = |dir: &Path| dir.canonicalize().ok();
    real(parent).is_some_and(|parent| Some(parent) == real(&files))
}

/// Renders a page with Poppler's `pdftoppm`, after `pdfinfo` gives its size, when they are on the PATH.
pub(crate) async fn render_page(
    processes: &Processes,
    owner: u64,
    path_env: &str,
    pdf: &Path,
    page: u32,
    fit: impl FnOnce((f64, f64)) -> Result<Fit, CoreError>,
) -> Result<Drawn, CoreError> {
    let missing = || CoreError::not_found(messages::no_poppler());
    let pdfinfo = find_tool("pdfinfo", path_env).ok_or_else(missing)?;
    let pdftoppm = find_tool("pdftoppm", path_env).ok_or_else(missing)?;
    let number = page.to_string();
    let mut info = process::tool(&pdfinfo, path_env);
    info.args(["-f", &number, "-l", &number]).arg(pdf);
    let (_, said, _) = process::run(processes, Some(owner), info, Some(POPPLER)).await?;
    let size =
        page_size(&said, page).ok_or_else(|| CoreError::bad_request(messages::no_page(page)))?;
    let fit = fit(size)?;
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("page");
    let pixels = |points: f64| ((points * fit.scale).round() as u32).to_string();
    let mut render = process::tool(&pdftoppm, path_env);
    render
        .args([
            "-png",
            "-singlefile",
            "-cropbox",
            "-f",
            &number,
            "-l",
            &number,
        ])
        .args(["-r", &format!("{:.6}", fit.scale * 72.0)])
        .args(["-x", &pixels(fit.region.x), "-y", &pixels(fit.region.y)])
        .args(["-W", &fit.width.to_string(), "-H", &fit.height.to_string()])
        .arg(pdf)
        .arg(&out);
    let (code, said, _) = process::run(processes, Some(owner), render, Some(POPPLER)).await?;
    match fs::read(out.with_extension("png")) {
        Ok(png) if code == 0 => Ok((png, size, fit)),
        _ => Err(CoreError::internal(messages::page_unrendered(said.trim()))),
    }
}

/// How long one of Poppler's tools may take.
const POPPLER: Duration = Duration::from_secs(60);

/// The first pages' text, each ended by a form feed, and the title the metadata gives, read with Poppler's
/// `pdftotext` and `pdfinfo` when they are on the PATH.
pub(crate) async fn pdf_text(
    processes: &Processes,
    owner: u64,
    path_env: &str,
    pdf: &Path,
    pages: usize,
) -> Result<(String, Option<String>), CoreError> {
    let missing = || CoreError::not_found(messages::no_poppler_text());
    let pdftotext = find_tool("pdftotext", path_env).ok_or_else(missing)?;
    let pdfinfo = find_tool("pdfinfo", path_env).ok_or_else(missing)?;
    let out = tempfile::NamedTempFile::new()?;
    let mut text = process::tool(&pdftotext, path_env);
    text.args(["-l", &pages.to_string()])
        .arg(pdf)
        .arg(out.path());
    let mut info = process::tool(&pdfinfo, path_env);
    info.arg(pdf);
    let (read, described) = tokio::try_join!(
        process::run(processes, Some(owner), text, Some(POPPLER)),
        process::run(processes, Some(owner), info, Some(POPPLER)),
    )?;
    match read {
        (0, _, false) => {}
        (_, said, _) => return Err(CoreError::bad_request(messages::pdf_unread(said.trim()))),
    }
    let title = described
        .1
        .lines()
        .find_map(|line| line.strip_prefix("Title:"));
    let title = title.map(|title| title.trim().to_owned());
    Ok((crate::lossy_string(fs::read(out.path())?), title))
}

/// A page's size in points from what `pdfinfo` says of it, turned as it is shown.
fn page_size(said: &str, page: u32) -> Option<(f64, f64)> {
    let field = |name: &str| {
        let prefix = format!("Page {page} {name}:");
        said.lines().find_map(|line| {
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            Some(line.strip_prefix(&prefix)?.trim().to_owned())
        })
    };
    let size = field("size")?;
    let mut numbers = size.split_whitespace();
    let width: f64 = numbers.next()?.parse().ok()?;
    let height: f64 = numbers.nth(1)?.parse().ok()?;
    let turned = field("rot").and_then(|rot| rot.parse::<i32>().ok());
    match turned.map(|rot| rot.rem_euclid(180)) {
        Some(90) => Some((height, width)),
        _ => Some((width, height)),
    }
}

/// An old Word document is converted by macOS's textutil, which Linux hasn't.
pub(crate) async fn docx_from_doc(
    _processes: &Processes,
    _doc: &Path,
    _docx: &Path,
    _path_env: &str,
) -> Result<(), CoreError> {
    Err(CoreError::bad_request(messages::doc_needs_mac()))
}

pub(crate) fn git_runs(_: &Path) -> bool {
    true
}

pub(crate) fn put_back(trashed: &Path, to: &Path) -> io::Result<()> {
    rename_exclusive(trashed, to)?;
    let trash = trashed.parent().and_then(Path::parent);
    if let (Some(trash), Some(name)) = (trash, trashed.file_name()) {
        let _ = fs::remove_file(record(trash, name));
    }
    Ok(())
}

pub(crate) fn flush(file: &File, flush: Flush) -> io::Result<()> {
    match flush {
        Flush::Full => file.sync_all(),
        Flush::Ordered => file.sync_data(),
    }
}

pub(crate) fn copy_xattrs(from: &Path, to: &File) {
    let Ok(from) = File::open(from) else {
        return;
    };
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    // A length the kernel reports is negative on failure, and then nothing is read.
    let sized = |length: isize| vec![0_u8; usize::try_from(length).unwrap_or(0)];
    unsafe {
        let mut names = sized(libc::flistxattr(from, std::ptr::null_mut(), 0));
        let listed = libc::flistxattr(from, names.as_mut_ptr().cast(), names.len());
        names.truncate(usize::try_from(listed).unwrap_or(0));
        for name in names.split_inclusive(|&byte| byte == 0) {
            let name = name.as_ptr().cast();
            let mut value = sized(libc::fgetxattr(from, name, std::ptr::null_mut(), 0));
            let read = libc::fgetxattr(from, name, value.as_mut_ptr().cast(), value.len());
            // A zero-length buffer returns the current size without reading the value.
            if let Ok(read) = usize::try_from(read)
                && let Some(value) = value.get(..read)
            {
                libc::fsetxattr(to, name, value.as_ptr().cast(), value.len(), 0);
            }
        }
    }
}

pub(crate) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_encoded_bytes())?;
    let to = CString::new(to.as_os_str().as_encoded_bytes())?;
    let (here, flags) = (libc::AT_FDCWD, libc::RENAME_NOREPLACE);
    if unsafe { libc::renameat2(here, from.as_ptr(), here, to.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pages_size_is_read_from_pdfinfo_turned_as_shown() {
        let said =
            "Pages:           3\nPage    2 size: 612 x 792 pts (letter)\nPage    2 rot:  0\n";
        assert_eq!(page_size(said, 2), Some((612.0, 792.0)));
        assert_eq!(page_size(said, 1), None);
        let turned = "Page    1 size: 595.276 x 841.89 pts (A4)\nPage    1 rot:  270\n";
        assert_eq!(page_size(turned, 1), Some((841.89, 595.276)));
    }

    #[test]
    fn trash_keeps_both_payloads_with_or_without_the_first_record() {
        let dir = tempfile::tempdir().unwrap();
        let (trash, file) = (dir.path().join("Trash"), dir.path().join("a b.tex"));
        fs::write(&file, "first").unwrap();
        let first = trash_in(&trash, &file).unwrap();
        assert_eq!(first, trash.join("files/a b.tex"));
        let first_info = trash.join("info/a b.tex.trashinfo");
        let second_info = trash.join("info/a b.tex.1.trashinfo");
        let from = file.to_str().unwrap().replace(' ', "%20");
        let header = format!("[Trash Info]\nPath={from}\nDeletionDate=");

        fs::write(&file, "second").unwrap();
        for has_record in [true, false] {
            if !has_record {
                fs::remove_file(&first_info).unwrap();
            }
            let second = trash_in(&trash, &file).unwrap();
            assert_eq!(second, trash.join("files/a b.tex.1"));
            let info = fs::read_to_string(&second_info).unwrap();
            assert!(info.starts_with(&header), "{info}");
            put_back(&second, &file).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), "second");
            assert!(!second_info.exists());
            assert_eq!(first_info.exists(), has_record);
            let taken = put_back(&first, &file).unwrap_err();
            assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(&first).unwrap(), "first");
        }
    }

    #[test]
    fn a_files_attributes_are_copied_where_the_volume_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        fs::write(&from, "").unwrap();
        let to = File::create(to).unwrap();
        let path = CString::new(from.as_os_str().as_encoded_bytes()).unwrap();
        let (name, value) = (c"user.texlocal", b"kept");
        let set = unsafe {
            let value = value.as_ptr().cast();
            libc::setxattr(path.as_ptr(), name.as_ptr(), value, 4, 0)
        };
        if set != 0 {
            // A volume without user attributes, such as some temporary ones, has nothing to copy.
            assert_eq!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::ENOTSUP)
            );
            return;
        }
        let empty = c"user.texlocal.empty".as_ptr();
        let set = unsafe { libc::setxattr(path.as_ptr(), empty, value.as_ptr().cast(), 0, 0) };
        assert_eq!(set, 0);
        copy_xattrs(&from, &to);
        let length = unsafe { libc::fgetxattr(to.as_raw_fd(), empty, std::ptr::null_mut(), 0) };
        assert_eq!(length, 0);
        let mut read = [0_u8; 8];
        let length = unsafe {
            let read = read.as_mut_ptr().cast();
            libc::fgetxattr(to.as_raw_fd(), name.as_ptr(), read, 8)
        };
        assert_eq!(&read[..length as usize], value);
    }
}
