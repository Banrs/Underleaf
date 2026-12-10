//! BibTeX fetched for a DOI or an arXiv identifier, from where `cite::citation_source` says to ask.

use std::path::Path;
use std::time::Duration;

use texlocal_latex::cite::CitationSource;
use tokio::process::Command;

use crate::error::CoreError;
use crate::messages;
use crate::packages::said;
use crate::process::{self, Processes};

/// How long curl may take, connecting and reading together.
const MAX_TIME: &str = "20";
/// A backstop for curl itself, should it not stop at its own limit.
const TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) async fn fetch(
    processes: &Processes,
    owner: u64,
    source: &CitationSource,
    path_env: &str,
) -> Result<String, CoreError> {
    let host = host(&source.url);
    let body = tempfile::NamedTempFile::new()?;
    let command = curl(source, body.path(), path_env);
    let (code, out, timed_out) =
        process::run(processes, Some(owner), command, Some(TIMEOUT)).await?;
    // `--write-out` goes to stdout, which comes before anything curl said on stderr.
    let status = out.get(..3).and_then(|status| status.parse::<u16>().ok());
    match (code, status) {
        _ if timed_out => Err(CoreError::unavailable(messages::reference_timed_out(host))),
        (0, Some(200..=299)) => Ok(crate::lossy_string(std::fs::read(body.path())?)),
        (0, Some(404)) => Err(CoreError::not_found(messages::no_reference(
            &source.id, host,
        ))),
        (0, Some(status)) => Err(CoreError::unavailable(messages::reference_refused(
            host, status,
        ))),
        (6 | 7, _) => Err(CoreError::unavailable(messages::reference_unreachable(
            host,
        ))),
        (28, _) => Err(CoreError::unavailable(messages::reference_timed_out(host))),
        _ => Err(CoreError::internal(messages::reference_failed(
            host,
            said(&out),
        ))),
    }
}

fn curl(source: &CitationSource, to: &Path, path_env: &str) -> Command {
    let mut command = process::tool(Path::new("/usr/bin/curl"), path_env);
    command
        // Not the person's ~/.curlrc, which must come first to be skipped; and a BibTeX entry is small.
        .arg("--disable")
        .args(["--max-filesize", "1000000"])
        .args(["--silent", "--show-error", "--location"])
        .args(["--max-time", MAX_TIME])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .arg("--header")
        .arg(format!("Accept: {}", source.accept))
        .args(["--write-out", "%{http_code}"])
        .arg("--output")
        .arg(to)
        .arg(&source.url);
    command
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
