use std::collections::HashMap;
use std::io::{Error, ErrorKind};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use texlocal_latex::synctex::{Shown, SyncTex};
use texlocal_latex::syntax::{SyncLines, sync_lines};
use texlocal_latex::utf16;
use texlocal_latex::wordmatch::find_in_source;
use tokio::task::JoinHandle;

use crate::error::CoreError;
use crate::messages;
use crate::paths::{Project, disk_spelling, source_rel};
use crate::stamp::Kept;

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ForwardLoc {
    pub page: f64,
    pub h: Option<f64>,
    pub v: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub matches: Vec<Self>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageClick {
    text: String,
    at: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct InverseLoc {
    pub file: String,
    pub line: u32,
    pub column: Option<u32>,
}

/// The SyncTeX file beside a PDF. A build writes it plain, since gzipping it took the engine a sixth as long again on a
/// 400-page book, and an earlier build or another tool may have left a gzipped one: the one written last is the PDF's.
pub(crate) fn synctex_file(pdf: &Path) -> Option<PathBuf> {
    let written = |file: &PathBuf| {
        let meta = std::fs::metadata(file).ok().filter(|meta| meta.is_file())?;
        Some(meta.modified().ok())
    };
    let files = ["synctex.gz", "synctex"].map(|ext| pdf.with_extension(ext));
    let files = files
        .into_iter()
        .filter_map(|file| Some((written(&file)?, file)));
    files
        .max_by_key(|(written, _)| *written)
        .map(|(_, file)| file)
}

/// A session's parsed SyncTeX: its build's and its live revision's, each kept apart so that forgetting one leaves the
/// other, and both gone with the session. A 400-page book's is 62 MB.
pub(crate) struct Parsed {
    built: Arc<Kept<SyncTex>>,
    live: Arc<Kept<SyncTex>>,
}

/// One of a session's two, with how many times it had forgotten when a job was made.
struct Noted {
    kept: Arc<Kept<SyncTex>>,
    forgets: u64,
}

/// What a job on another thread reads a session's SyncTeX through. The session makes it on its own thread before the
/// job starts, so a job that was waiting or reading when the session forgot a PDF doesn't keep what it read after.
pub(crate) struct Reader {
    built: Noted,
    live: Noted,
}

impl Default for Parsed {
    fn default() -> Self {
        let one = || Arc::new(Kept::holding(1));
        Self {
            built: one(),
            live: one(),
        }
    }
}

impl Parsed {
    pub fn reader(&self) -> Reader {
        Reader {
            built: Noted::now(&self.built),
            live: Noted::now(&self.live),
        }
    }

    pub fn warm_built(&self, pdf: PathBuf) -> JoinHandle<()> {
        Noted::now(&self.built).warm(pdf)
    }

    pub fn warm_live(&self, pdf: PathBuf) -> JoinHandle<()> {
        Noted::now(&self.live).warm(pdf)
    }

    /// Drops what was parsed for a build that was cleaned.
    pub fn forget_built(&self) {
        self.built.forget(|_| true);
    }

    /// Drops what was parsed for the live revisions but the one shown, which nothing asks for again.
    pub fn forget_live(&self, shown: Option<&Path>) {
        let kept = shown.map(|pdf| ["synctex", "synctex.gz"].map(|ext| pdf.with_extension(ext)));
        let kept = kept.as_ref().map_or(&[][..], |kept| kept);
        self.live
            .forget(|file| !kept.iter().any(|kept| kept == file));
    }
}

impl Noted {
    fn now(kept: &Arc<Kept<SyncTex>>) -> Self {
        Self {
            forgets: kept.forgets(),
            kept: Arc::clone(kept),
        }
    }

    fn warm(self, pdf: PathBuf) -> JoinHandle<()> {
        tokio::task::spawn_blocking(move || drop(self.beside(&pdf)))
    }

    fn beside(&self, pdf: &Path) -> std::io::Result<Arc<SyncTex>> {
        let file = synctex_file(pdf).ok_or(ErrorKind::NotFound)?;
        self.kept.get_since(Some(self.forgets), &file, |file| {
            let bytes = std::fs::read(file)?;
            SyncTex::read(bytes)
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, "not a SyncTeX file"))
        })
    }
}

impl Reader {
    /// The SyncTeX of the live PDF given, else of the project's built one.
    pub fn of(&self, project: &Project, live: Option<&Path>) -> Result<Arc<SyncTex>, CoreError> {
        let parsed = match live {
            Some(live) => self.live.beside(live),
            None => {
                let built = project.built_pdf();
                let built = built.ok_or_else(|| CoreError::not_found(messages::no_pdf_yet()))?;
                self.built.beside(&built)
            }
        };
        parsed.map_err(|_| CoreError::not_found(messages::no_synctex()))
    }
}

fn source_file(project: &Project, name: &str) -> Option<String> {
    source_rel(project, name).and_then(|rel| disk_spelling(&project.root, &rel))
}

pub(crate) fn forward(
    sync: &SyncTex,
    project: &Project,
    file: &str,
    lines: &SyncLines,
) -> Result<ForwardLoc, CoreError> {
    let tag = tagged(sync, project, file)?;
    let mut matches: Vec<_> = (sync.forward(tag, lines).into_iter())
        .filter(|shown| shown.page >= 1)
        .map(located)
        .collect();
    let mut first = matches
        .first()
        .cloned()
        .ok_or_else(|| CoreError::not_found(messages::no_output_here()))?;
    matches.sort_by(|a, b| {
        a.page
            .total_cmp(&b.page)
            .then_with(|| a.v.unwrap_or(0.0).total_cmp(&b.v.unwrap_or(0.0)))
            .then_with(|| a.h.unwrap_or(0.0).total_cmp(&b.h.unwrap_or(0.0)))
    });
    matches.dedup();
    first.matches = matches;
    Ok(first)
}

/// Where lines were typeset on one page, as one box, and how far they run past the width TeX set them to, in points.
pub(crate) type PageArea = (ForwardLoc, f64);

/// Finds where lines of a file were typeset, as one box on each page they're on from the first, matching the
/// SyncTeX's inputs to the project's files once for every lookup. The lines can be all of one paragraph.
pub(crate) fn areas(
    sync: Arc<SyncTex>,
    project: &Project,
) -> impl Fn(&str, RangeInclusive<u32>, bool) -> Vec<PageArea> + use<> {
    let mut tags = HashMap::new();
    for (tag, name) in sync.inputs() {
        if let Some(file) = source_file(project, name) {
            tags.entry(file).or_insert(tag);
        }
    }
    move |file: &str, lines, paragraph| {
        let Some(&tag) = tags.get(file) else {
            return Vec::new();
        };
        let areas = sync.areas(tag, lines, paragraph).into_iter();
        let shown = areas.filter(|(shown, _)| shown.page >= 1);
        shown
            .map(|(shown, over)| (located(shown), f64::from(over)))
            .collect()
    }
}

fn tagged(sync: &SyncTex, project: &Project, file: &str) -> Result<i32, CoreError> {
    sync.inputs()
        .find(|(_, name)| source_file(project, name).as_deref() == Some(file))
        .map(|(tag, _)| tag)
        .ok_or_else(|| CoreError::not_found(messages::no_match_in_pdf()))
}

fn located(shown: Shown) -> ForwardLoc {
    let finite = |value: f32| Some(f64::from(value)).filter(|value| value.is_finite());
    ForwardLoc {
        page: f64::from(shown.page),
        h: finite(shown.h),
        v: finite(shown.v),
        width: finite(shown.width),
        height: finite(shown.height),
        matches: Vec::new(),
    }
}

// The lines of one project file that a page typesets, from the first to the last.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PageSpan {
    pub file: String,
    pub from: u32,
    pub to: u32,
}

/// The project's source lines on a page, by file in the order the page reaches them. Files outside the project, such
/// as a class or a package, are left out.
pub(crate) fn page_lines(
    sync: &SyncTex,
    project: &Project,
    page: u32,
) -> Result<Vec<PageSpan>, CoreError> {
    let page = i32::try_from(page).ok().filter(|page| *page >= 1);
    let lines = page.and_then(|page| sync.page_lines(page));
    let lines = lines.ok_or_else(|| CoreError::bad_request(messages::no_such_page()))?;
    let mut spans: Vec<PageSpan> = Vec::new();
    for (name, from, to) in lines {
        let Some(file) = source_file(project, name) else {
            continue;
        };
        let (from, to) = (from.max(1) as u32, to.max(1) as u32);
        match spans.iter_mut().find(|span| span.file == file) {
            Some(span) => (span.from, span.to) = (span.from.min(from), span.to.max(to)),
            None => spans.push(PageSpan { file, from, to }),
        }
    }
    Ok(spans)
}

pub(crate) fn inverse(
    sync: &SyncTex,
    project: &Project,
    page: f64,
    x: f64,
    y: f64,
    click: Option<PageClick>,
    typeset: &dyn Fn(&str) -> Option<String>,
) -> Result<InverseLoc, CoreError> {
    if !(page.is_finite() && x.is_finite() && y.is_finite()) || page < 1.0 {
        return Err(CoreError::bad_request(messages::invalid_pdf_place()));
    }
    let root = &project.root;
    let (name, line) = sync
        .inverse(page as i32, x as f32, y as f32)
        .and_then(|(name, line)| Some((name, u32::try_from(line).ok()?)))
        .ok_or_else(|| CoreError::not_found(messages::no_match_in_source()))?;
    let rel = source_file(project, name)
        .ok_or_else(|| CoreError::not_found(messages::no_source_file()))?;
    let disk = || Some(crate::lossy_string(std::fs::read(root.join(&rel)).ok()?));
    let source = typeset(&rel).or_else(disk);
    if let Some(text) = source.as_deref()
        && let SyncLines::Whole(picture) = sync_lines(text, line)
    {
        let line = *picture.start();
        let begin = text.lines().nth(line as usize - 1).unwrap_or_default();
        let column = begin
            .find("\\begin")
            .map(|byte| utf16::len(&begin[..byte]) as u32);
        return Ok(InverseLoc {
            file: rel,
            line,
            column,
        });
    }
    let found = click
        .and_then(|PageClick { text, at }| find_in_source(source.as_deref()?, line, &text, at));
    Ok(InverseLoc {
        file: rel,
        line: found.map_or(line, |(line, _)| line),
        column: found.map(|(_, column)| column),
    })
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::Write;

    use super::*;

    const SYNCTEX: &str = "SyncTeX Version:1\nInput:1:main.tex\nOutput:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n{1\n[1,3:0,800:600,800,0\n(1,3:100,100:400,10,2\ng1,3:150,100\n)\n]\n}1\nPostamble:\n";

    #[tokio::test]
    async fn a_warmed_synctex_is_kept_until_forgotten_and_not_by_a_job_from_before_that() {
        let dir = tempfile::tempdir().unwrap();
        let pdfs = ["live.pdf", "main.pdf"].map(|name| dir.path().join(name));
        let files = pdfs.each_ref().map(|pdf| pdf.with_extension("synctex"));
        for file in &files {
            fs::write(file, SYNCTEX).unwrap();
        }
        let modified = files
            .each_ref()
            .map(|file| fs::metadata(file).unwrap().modified().unwrap());
        // A file's stamp stays as it was, so what is read after tells kept from read again.
        let put = |which: usize, bytes: &[u8]| {
            let mut same = File::options().write(true).open(&files[which]).unwrap();
            same.write_all(bytes).unwrap();
            same.set_modified(modified[which]).unwrap();
        };
        let junk = vec![b'x'; SYNCTEX.len()];
        let [live, built] = &pdfs;
        let parsed = Parsed::default();
        let kept = || parsed.reader().live.beside(live).is_ok();
        let waiting = parsed.reader();
        parsed.warm_live(live.clone()).await.unwrap();
        put(0, &junk);
        assert!(kept());
        parsed.forget_live(Some(live));
        assert!(kept());
        parsed.forget_live(None);
        assert!(!kept(), "the junk is read");
        put(0, SYNCTEX.as_bytes());
        assert_eq!(waiting.live.beside(live).unwrap().inputs().count(), 1);
        put(0, &junk);
        assert!(
            !kept(),
            "a job that was waiting when its PDF was forgotten kept what it read"
        );
        // What Live Preview forgot is nothing to a job reading the build's.
        assert!(waiting.built.beside(built).is_ok());
        put(1, &junk);
        assert!(parsed.reader().built.beside(built).is_ok());
        parsed.forget_built();
        assert!(parsed.reader().built.beside(built).is_err());
    }

    #[test]
    fn the_synctex_written_last_is_the_pdfs_and_the_plain_one_when_both_were_written_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("main.pdf");
        let (plain, gzipped) = (
            dir.path().join("main.synctex"),
            dir.path().join("main.synctex.gz"),
        );
        assert_eq!(synctex_file(&pdf), None);
        fs::write(&gzipped, "").unwrap();
        assert_eq!(synctex_file(&pdf).as_ref(), Some(&gzipped));
        fs::write(&plain, "").unwrap();
        let written = fs::metadata(&plain).unwrap().modified().unwrap();
        let at = |file: &Path, time| {
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(time)
                .unwrap()
        };
        at(&gzipped, written);
        assert_eq!(synctex_file(&pdf).as_ref(), Some(&plain));
        at(&gzipped, written + std::time::Duration::from_secs(1));
        assert_eq!(synctex_file(&pdf).as_ref(), Some(&gzipped));
        at(&plain, written + std::time::Duration::from_secs(2));
        assert_eq!(synctex_file(&pdf).as_ref(), Some(&plain));
    }
}
