use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use objc2::AnyThread;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFMutableData, CFString, CFURL, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGPDFBox, CGPDFDocument, CGPDFPage, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSFileManager, NSString, NSURL};
use objc2_image_io::CGImageDestination;
use objc2_pdf_kit::{PDFDocument, PDFDocumentTitleAttribute};

use crate::atomic::Flush;
use crate::error::CoreError;
use crate::messages;
use crate::packages::said;
use crate::pageimage::{Drawn, Fit};
use crate::process::{self, Processes};

pub(crate) fn trash(path: &Path) -> Result<PathBuf, CoreError> {
    let failed = |said: String| CoreError::internal(messages::trash_failed(said));
    let unnamed = || failed(path.display().to_string());
    let url = NSURL::from_file_path(path).ok_or_else(unnamed)?;
    let mut trashed = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut trashed))
        .map_err(|err| failed(err.localizedDescription().to_string()))?;
    trashed
        .and_then(|url| url.to_file_path())
        .ok_or_else(unnamed)
}

/// Whether `git` is one that runs: `/usr/bin/git` only asks to install the command line tools until they are.
pub(crate) fn git_runs(git: &Path) -> bool {
    let tools = [
        "/var/db/xcode_select_link",
        "/Library/Developer/CommandLineTools/usr/bin/git",
    ];
    git != Path::new("/usr/bin/git") || tools.iter().any(|tools| Path::new(tools).exists())
}

pub(crate) fn put_back(trashed: &Path, to: &Path) -> io::Result<()> {
    rename_exclusive(trashed, to)
}

/// Whether the item is in a Trash, where `trash` puts it: the home folder's, or a volume's `.Trashes/<user>`.
pub(crate) fn in_trash(path: &Path) -> bool {
    let Some(parent) = path.parent().and_then(|parent| parent.canonicalize().ok()) else {
        return false;
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let home_trash = home.and_then(|home| home.join(".Trash").canonicalize().ok());
    let volume_trash = parent.parent().and_then(Path::file_name) == Some(".Trashes".as_ref());
    Some(&parent) == home_trash.as_ref() || volume_trash
}

/// Renders a page with CoreGraphics into an sRGB bitmap on white, and encodes it as PNG with ImageIO.
pub(crate) async fn render_page(
    _processes: &Processes,
    _owner: u64,
    _path_env: &str,
    pdf: &Path,
    page: u32,
    fit: impl FnOnce((f64, f64)) -> Result<Fit, CoreError> + Send + 'static,
) -> Result<Drawn, CoreError> {
    let pdf = pdf.to_owned();
    let rendering = tokio::task::spawn_blocking(move || render_now(&pdf, page, fit));
    let failed = |err| CoreError::internal(messages::unexpected(err));
    rendering.await.map_err(failed)?
}

fn render_now(
    pdf: &Path,
    page: u32,
    fit: impl FnOnce((f64, f64)) -> Result<Fit, CoreError>,
) -> Result<Drawn, CoreError> {
    let failed = || CoreError::internal(messages::page_unrendered(pdf.display()));
    let url = CFURL::from_file_path(pdf).ok_or_else(failed)?;
    let document = CGPDFDocument::with_url(Some(&url)).ok_or_else(failed)?;
    let sheet = CGPDFDocument::page(Some(&document), page as usize)
        .ok_or_else(|| CoreError::bad_request(messages::no_page(page)))?;
    let sheet = Some(&*sheet);
    let cropped = CGPDFPage::box_rect(sheet, CGPDFBox::CropBox).size;
    let turned = CGPDFPage::rotation_angle(sheet).rem_euclid(180) == 90;
    let size = match turned {
        true => (cropped.height, cropped.width),
        false => (cropped.width, cropped.height),
    };
    let fit = fit(size)?;
    let (width, height) = (fit.width as usize, fit.height as usize);
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).ok_or_else(failed)?;
    let info = CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0;
    let null = std::ptr::null_mut();
    let context = unsafe { CGBitmapContextCreate(null, width, height, 8, 0, Some(&space), info) };
    let context = context.ok_or_else(failed)?;
    let c = Some(&*context);
    CGContext::set_rgb_fill_color(c, 1.0, 1.0, 1.0, 1.0);
    let pixels = CGSize::new(width as f64, height as f64);
    CGContext::fill_rect(c, CGRect::new(CGPoint::ZERO, pixels));
    // CoreGraphics counts up from the bottom-left corner; the region counts down from the top-left one.
    let region = fit.region;
    CGContext::scale_ctm(c, fit.scale, fit.scale);
    CGContext::translate_ctm(c, -region.x, region.y + region.height - size.1);
    let shown = CGRect::new(CGPoint::ZERO, CGSize::new(size.0, size.1));
    let placed = CGPDFPage::drawing_transform(sheet, CGPDFBox::CropBox, shown, 0, true);
    CGContext::concat_ctm(c, placed);
    CGContext::draw_pdf_page(c, sheet);
    let image = CGBitmapContextCreateImage(c).ok_or_else(failed)?;
    let data = CFMutableData::new(None, 0).ok_or_else(failed)?;
    let png = CFString::from_static_str("public.png");
    let destination = unsafe { CGImageDestination::with_data(&data, &png, 1, None) };
    let destination = destination.ok_or_else(failed)?;
    unsafe { destination.add_image(&image, None) };
    if !unsafe { destination.finalize() } {
        return Err(failed());
    }
    Ok((data.to_vec(), size, fit))
}

/// The first pages' text, each ended by a form feed as Poppler ends them, and the title the metadata gives, read with
/// PDFKit.
pub(crate) async fn pdf_text(
    _processes: &Processes,
    _owner: u64,
    _path_env: &str,
    pdf: &Path,
    pages: usize,
) -> Result<(String, Option<String>), CoreError> {
    let pdf = pdf.to_owned();
    let reading = tokio::task::spawn_blocking(move || autoreleasepool(|_| read_now(&pdf, pages)));
    let failed = |err| CoreError::internal(messages::unexpected(err));
    reading.await.map_err(failed)?
}

fn read_now(pdf: &Path, pages: usize) -> Result<(String, Option<String>), CoreError> {
    let unread = || CoreError::bad_request(messages::pdf_unread(pdf.display()));
    let url = NSURL::from_file_path(pdf).ok_or_else(unread)?;
    let document = unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &url) };
    let document = document.ok_or_else(unread)?;
    // `pageAtIndex:` raises an exception for a page past the last.
    let count = unsafe { document.pageCount() }.min(pages);
    let text = (0..count).map(|index| {
        let page = unsafe { document.pageAtIndex(index) };
        let text = page.and_then(|page| unsafe { page.string() });
        format!(
            "{}\u{c}",
            text.map(|text| text.to_string()).unwrap_or_default()
        )
    });
    let attributes = unsafe { document.documentAttributes() };
    let title =
        attributes.and_then(|found| found.objectForKey(unsafe { PDFDocumentTitleAttribute }));
    let title = title.and_then(|title| title.downcast::<NSString>().ok());
    Ok((text.collect(), title.map(|title| title.to_string())))
}

/// Converts an old Word document to `.docx` with macOS's own textutil.
pub(crate) async fn docx_from_doc(
    processes: &Processes,
    doc: &Path,
    docx: &Path,
    path_env: &str,
) -> Result<(), CoreError> {
    let mut textutil = process::tool(Path::new("/usr/bin/textutil"), path_env);
    textutil
        .args(["-convert", "docx", "-output"])
        .arg(docx)
        .arg(doc);
    let timeout = Some(Duration::from_secs(120));
    match process::run(processes, None, textutil, timeout).await? {
        (0, _, false) => Ok(()),
        (_, out, _) => Err(CoreError::bad_request(messages::doc_unconverted(said(
            &out,
        )))),
    }
}

pub(crate) fn flush(file: &File, flush: Flush) -> io::Result<()> {
    match flush {
        Flush::Full => file.sync_all(),
        Flush::Ordered => match unsafe { libc::fcntl(file.as_raw_fd(), libc::F_BARRIERFSYNC) } {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        },
    }
}

pub(crate) fn copy_xattrs(from: &Path, to: &File) {
    if let Ok(from) = File::open(from) {
        unsafe {
            libc::fcopyfile(
                from.as_raw_fd(),
                to.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_XATTR,
            );
        }
    }
}

pub(crate) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_encoded_bytes())?;
    let to = CString::new(to.as_os_str().as_encoded_bytes())?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
