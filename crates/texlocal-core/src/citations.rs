//! References looked up: BibTeX fetched for a DOI or an arXiv identifier, from where `cite::citation_source` says to
//! ask; candidates found by words, from Crossref and PubMed; the person's Zotero library, asked on the loopback; and
//! what identifies a paper, read from its PDF.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use texlocal_latex::cite::{self, PdfReference};
use texlocal_latex::lookup::{self, BETTER_BIBTEX, Candidate};
use texlocal_latex::message::Message;
use tokio::process::Command;

use crate::error::{CoreError, ErrorKind};
use crate::packages::said;
use crate::process::{self, Processes};
use crate::service::Service;
use crate::{messages, sys};

/// How long curl may take, connecting and reading together.
const MAX_TIME: &str = "20";
/// A backstop for curl itself, should it not stop at its own limit.
const TIMEOUT: Duration = Duration::from_secs(30);
/// The most of a PDF that is read for what identifies it.
const MAX_PDF: u64 = 200 << 20;
/// The pages of a PDF whose text is read.
const PAGES: usize = 2;
const ZOTERO: &str = "Zotero";

/// The BibTeX for a DOI, an arXiv identifier or an item of the Zotero library, and whether its key is the person's own.
pub(crate) async fn fetch(
    service: &Service,
    owner: u64,
    id: &str,
) -> Result<(String, bool), CoreError> {
    if let Some(key) = lookup::zotero_key(id) {
        return from_zotero(service, owner, key).await;
    }
    let Some(source) = cite::citation_source(id) else {
        return Err(CoreError::bad_request(messages::not_a_reference(id.trim())));
    };
    let (processes, path_env) = (&service.processes, service.tool_paths().0);
    match get(processes, owner, &source.url, &source.accept, &path_env).await {
        Err(err) if err.kind == ErrorKind::NotFound => Err(CoreError::not_found(
            messages::no_reference(&source.id, host(&source.url)),
        )),
        fetched => fetched.map(|fetched| (fetched, false)),
    }
}

/// What Crossref and PubMed find for some words, asked at once and merged in that order. Only the words are sent.
pub(crate) async fn search(
    processes: &Processes,
    owner: u64,
    query: &str,
    path_env: &str,
) -> Result<Vec<Candidate>, CoreError> {
    if query.trim().is_empty() {
        return Err(CoreError::bad_request(messages::nothing_to_find()));
    }
    let pubmed = async {
        let url = lookup::pubmed_search(query);
        let ids = ask(processes, owner, &url, path_env, lookup::pubmed_ids).await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = lookup::pubmed_summaries(&ids);
        ask(processes, owner, &url, path_env, lookup::pubmed_found).await
    };
    let url = lookup::crossref_search(query);
    let crossref = ask(processes, owner, &url, path_env, lookup::crossref_found);
    // One service failing leaves the other's matches; where it found none, the failure is the answer.
    match tokio::join!(crossref, pubmed) {
        (Err(err), Err(other)) if err.kind == ErrorKind::Internal => Err(other),
        (Err(err), Err(_)) => Err(err),
        (Ok(found), Err(err)) | (Err(err), Ok(found)) if found.is_empty() => Err(err),
        (crossref, pubmed) => Ok(lookup::merged([crossref, pubmed].into_iter().flatten())),
    }
}

/// What the person's Zotero library holds for some words.
pub(crate) async fn in_zotero(
    service: &Service,
    owner: u64,
    query: &str,
) -> Result<Vec<Candidate>, CoreError> {
    if query.trim().is_empty() {
        return Err(CoreError::bad_request(messages::nothing_to_find()));
    }
    let answer = match zotero(service, owner, &lookup::zotero_search(query), None).await? {
        (404, _) => return Err(CoreError::unavailable(messages::zotero_too_old())),
        (_, answer) => answer,
    };
    lookup::zotero_found(&answer).ok_or_else(zotero_unread)
}

/// An item of the Zotero library as BibTeX: Better BibTeX's export, under the person's own key, where it is installed
/// and keys the item, else Zotero's.
async fn from_zotero(
    service: &Service,
    owner: u64,
    key: &str,
) -> Result<(String, bool), CoreError> {
    let rpc = |request| zotero(service, owner, BETTER_BIBTEX, Some(request));
    if let (200..=299, answer) = rpc(lookup::better_bibtex_key(key)).await? {
        let keys = lookup::better_bibtex_result(&answer).ok_or_else(zotero_unread)?;
        if let Some(citation_key) = keys[key].as_str() {
            let (_, answer) = rpc(lookup::better_bibtex_entry(citation_key)).await?;
            let entry = lookup::better_bibtex_result(&answer);
            let entry = entry.as_ref().and_then(|entry| entry.as_str());
            return Ok((entry.ok_or_else(zotero_unread)?.to_owned(), true));
        }
    }
    match zotero(service, owner, &lookup::zotero_bibtex(key), None).await? {
        (404, _) => Err(CoreError::not_found(messages::no_reference(
            format!("zotero:{key}"),
            ZOTERO,
        ))),
        (_, entry) => Ok((entry, false)),
    }
}

/// The DOI or arXiv identifier a paper's PDF gives, and the title its metadata gives.
pub(crate) async fn in_pdf(
    service: &Service,
    owner: u64,
    path: &Path,
) -> Result<PdfReference, CoreError> {
    if !path.is_absolute() {
        return Err(CoreError::bad_request(messages::not_absolute(
            path.display(),
        )));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let meta = fs::metadata(path).map_err(CoreError::at(path))?;
    if meta.len() > MAX_PDF {
        return Err(CoreError::bad_request(messages::pdf_too_large(&name)));
    }
    // A PDF's header may come after up to 1024 bytes of something else.
    let mut start = Vec::new();
    if meta.is_file() {
        let file = File::open(path).map_err(CoreError::at(path))?;
        file.take(1024).read_to_end(&mut start)?;
    }
    if !start.windows(5).any(|header| header == b"%PDF-") {
        return Err(CoreError::bad_request(messages::not_a_pdf(&name)));
    }
    let path_env = service.tool_paths().0;
    let (text, title) = sys::pdf_text(&service.processes, owner, &path_env, path, PAGES).await?;
    Ok(cite::pdf_reference(&text, title.as_deref(), &name))
}

/// What a service answered `url`, read as JSON by `read`.
async fn ask<T>(
    processes: &Processes,
    owner: u64,
    url: &str,
    path_env: &str,
    read: fn(&str) -> Option<T>,
) -> Result<T, CoreError> {
    let answer = get(processes, owner, url, "application/json", path_env).await?;
    read(&answer).ok_or_else(|| CoreError::unavailable(messages::answer_unread(host(url))))
}

/// The body of a successful answer from `url`.
async fn get(
    processes: &Processes,
    owner: u64,
    url: &str,
    accept: &str,
    path_env: &str,
) -> Result<String, CoreError> {
    let host = host(url);
    let mut command = curl(url, path_env);
    command
        .args(["--location", "--proto", "=https", "--proto-redir", "=https"])
        .arg("--header")
        .arg(format!("Accept: {accept}"));
    let refused = |status| messages::reference_refused(host, status);
    let unreachable = messages::reference_unreachable(host);
    match answer(processes, owner, command, host, unreachable).await? {
        (200..=299, body) => Ok(body),
        (404, _) => Err(CoreError::not_found(refused(404))),
        (status, _) => Err(CoreError::unavailable(refused(status))),
    }
}

/// The status and body of Zotero's answer at `path`, to a JSON-RPC request if one is given, when it is a success or
/// 404. Zotero listens on the loopback only, so it is asked over plain HTTP, never through a proxy or a redirect.
async fn zotero(
    service: &Service,
    owner: u64,
    path: &str,
    request: Option<String>,
) -> Result<(u16, String), CoreError> {
    let url = format!("{}{path}", service.zotero());
    let mut command = curl(&url, &service.tool_paths().0);
    command.args([
        "--proto",
        "=http",
        "--noproxy",
        "*",
        "--connect-timeout",
        "2",
    ]);
    command.args(["--header", "Zotero-API-Version: 3"]);
    if let Some(request) = &request {
        let json = [
            "--header",
            "Content-Type: application/json",
            "--data-binary",
        ];
        command.args(json).arg(request);
    }
    let unreachable = messages::zotero_not_running();
    match answer(&service.processes, owner, command, ZOTERO, unreachable).await? {
        (status @ (200..=299 | 404), body) => Ok((status, body)),
        (403, _) => Err(CoreError::unavailable(messages::zotero_not_allowed())),
        (status, _) => Err(CoreError::unavailable(messages::reference_refused(
            ZOTERO, status,
        ))),
    }
}

/// The status and body of the answer curl got from `host`, or why there was none: `unreachable` when nothing
/// answered.
async fn answer(
    processes: &Processes,
    owner: u64,
    mut command: Command,
    host: &str,
    unreachable: Message,
) -> Result<(u16, String), CoreError> {
    let body = tempfile::NamedTempFile::new()?;
    command
        .args(["--write-out", "%{http_code}"])
        .arg("--output")
        .arg(body.path());
    let (code, out, timed_out) =
        process::run(processes, Some(owner), command, Some(TIMEOUT)).await?;
    // `--write-out` goes to stdout, which comes before anything curl said on stderr.
    let status = out.get(..3).and_then(|status| status.parse::<u16>().ok());
    match (code, status) {
        _ if timed_out => Err(CoreError::unavailable(messages::reference_timed_out(host))),
        (0, Some(status)) => Ok((status, crate::lossy_string(fs::read(body.path())?))),
        (6 | 7, _) => Err(CoreError::unavailable(unreachable)),
        (28, _) => Err(CoreError::unavailable(messages::reference_timed_out(host))),
        _ => Err(CoreError::internal(messages::reference_failed(
            host,
            said(&out),
        ))),
    }
}

fn curl(url: &str, path_env: &str) -> Command {
    let mut command = process::tool(Path::new("/usr/bin/curl"), path_env);
    command
        // Not the person's ~/.curlrc, which must come first to be skipped; and a BibTeX entry or a page of search
        // results is small.
        .arg("--disable")
        .args(["--max-filesize", "4000000"])
        .args(["--silent", "--show-error"])
        .args(["--max-time", MAX_TIME])
        .arg(url);
    command
}

fn zotero_unread() -> CoreError {
    CoreError::unavailable(messages::answer_unread(ZOTERO))
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_sources_host_is_named_without_its_scheme_or_path() {
        assert_eq!(super::host("https://doi.org/10.1000/a"), "doi.org");
        assert_eq!(
            super::host("https://arxiv.org/bibtex/1706.03762"),
            "arxiv.org"
        );
    }
}
