//! The system's curl, asked one way: the answer's status comes from `--write-out` and its body goes to a file. A
//! refusal is an answer here and not a failure of curl's, since what curl ends with for one differs between its
//! versions: 22 on curl 8.5.0, 56 on macOS 26's.

use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

use crate::error::CoreError;
use crate::packages::said;
use crate::process::Tools;

pub(crate) const HTTPS: [&str; 4] = ["--proto", "=https", "--proto-redir", "=https"];
/// Plain HTTP for a server on the loopback, never through a proxy or a redirect.
pub(crate) const LOOPBACK: [&str; 8] = [
    "--proto",
    "=http",
    "--proto-redir",
    "=http",
    "--noproxy",
    "*",
    "--max-redirs",
    "0",
];

/// How curl ended without an answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unanswered {
    /// Nothing answered: there is no network, or no such host.
    Unreachable,
    Stalled,
    /// Anything else, in curl's own words.
    Otherwise(String),
}

/// curl, still to be told what to ask.
pub(crate) fn curl(tools: &Tools) -> Command {
    let mut command = tools.command("/usr/bin/curl");
    // `--disable` skips the person's ~/.curlrc, and must come first to do so.
    command.args(["--disable", "--silent", "--show-error"]);
    command.args(["--write-out", "%{http_code}"]);
    command
}

/// The status of the answer to what `curl` asks, whose body is written to `body`.
pub(crate) async fn status(
    tools: &Tools,
    mut curl: Command,
    body: &Path,
    timeout: Option<Duration>,
) -> Result<Result<u16, Unanswered>, CoreError> {
    curl.arg("--output").arg(body);
    let ran = tools.run_apart(curl, timeout).await?;
    let (status, errors) = (crate::lossy_string(ran.out), crate::lossy_string(ran.err));
    Ok(ended(ran.code, ran.timed_out, &status, &errors))
}

/// The status and body of the answer to what `curl` asks.
pub(crate) async fn answer(
    tools: &Tools,
    curl: Command,
    timeout: Option<Duration>,
) -> Result<Result<(u16, Vec<u8>), Unanswered>, CoreError> {
    let body = tempfile::NamedTempFile::new()?;
    Ok(match status(tools, curl, body.path(), timeout).await? {
        Ok(status) => Ok((status, std::fs::read(body.path())?)),
        Err(unanswered) => Err(unanswered),
    })
}

fn ended(code: i32, timed_out: bool, status: &str, errors: &str) -> Result<u16, Unanswered> {
    match (code, status.parse()) {
        _ if timed_out => Err(Unanswered::Stalled),
        (0, Ok(status)) => Ok(status),
        (6 | 7, _) => Err(Unanswered::Unreachable),
        (28, _) => Err(Unanswered::Stalled),
        _ => Err(Unanswered::Otherwise(said(errors).to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_of_curl_ends_answered_unreachable_stalled_or_in_its_own_words() {
        assert_eq!(ended(0, false, "404", ""), Ok(404));
        for code in [6, 7] {
            let ended = ended(code, false, "000", "curl: (7) Failed to connect");
            assert_eq!(ended, Err(Unanswered::Unreachable));
        }
        let slow = "curl: (28) Operation too slow";
        assert_eq!(ended(28, false, "000", slow), Err(Unanswered::Stalled));
        assert_eq!(ended(0, true, "", ""), Err(Unanswered::Stalled));
        let curls = "curl: (63) Maximum file size exceeded";
        let other = ended(63, false, "200", &format!("{curls}\n"));
        assert_eq!(other, Err(Unanswered::Otherwise(curls.into())));
    }
}
