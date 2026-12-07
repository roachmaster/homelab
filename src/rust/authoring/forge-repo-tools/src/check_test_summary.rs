//! Fail-closed verification of `cargo test` summary output.
//! Rejects silent skips (zero passed tests or ignored tests above threshold).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use forge_core::io_client::IoClient;
use std::path::Path;

/// Aggregated counts parsed from `test result:` summary lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestSummary {
    pub suites: usize,
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
}

fn parse_counter(parts: &[&str], label: &str) -> Option<usize> {
    for part in parts {
        let mut tokens = part.split_whitespace();
        let Some(num) = tokens.next() else {
            continue;
        };
        if tokens.next() == Some(label) && tokens.next().is_none() {
            if let Ok(value) = num.parse::<usize>() {
                return Some(value);
            }
        }
    }
    None
}

/// Parse `cargo test` summary lines and enforce `passed >= min_passed` and `ignored <= max_ignored`.
pub fn parse_and_check_test_summary(
    output: &str,
    min_passed: usize,
    max_ignored: usize,
) -> Result<TestSummary, RepoToolError> {
    let mut summary = TestSummary::default();
    let mut all_ok = true;

    for raw in output.lines() {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix("test result: ") else {
            continue;
        };
        let Some((status, tail)) = rest.split_once('.') else {
            continue;
        };
        let parts: Vec<&str> = tail.split(';').collect();
        let Some(passed) = parse_counter(&parts, "passed") else {
            continue;
        };
        let Some(failed) = parse_counter(&parts, "failed") else {
            continue;
        };
        let Some(ignored) = parse_counter(&parts, "ignored") else {
            continue;
        };
        if status.trim() != "ok" {
            all_ok = false;
        }
        summary.suites += 1;
        summary.passed += passed;
        summary.failed += failed;
        summary.ignored += ignored;
    }

    if summary.suites == 0 {
        return Err(RepoToolError::Violation(
            "cargo test summary check failed closed: zero `test result:` lines found".into(),
        ));
    }
    if !all_ok || summary.failed > 0 {
        return Err(RepoToolError::Violation(format!(
            "cargo test summary check failed: {} failed across {} suite(s)",
            summary.failed, summary.suites
        )));
    }
    if summary.passed < min_passed {
        return Err(RepoToolError::Violation(format!(
            "cargo test summary check failed closed: executed passed count {} < required {}",
            summary.passed, min_passed
        )));
    }
    if summary.ignored > max_ignored {
        return Err(RepoToolError::Violation(format!(
            "cargo test summary check failed closed: ignored count {} > allowed {}",
            summary.ignored, max_ignored
        )));
    }
    Ok(summary)
}

/// Read a captured `cargo test` log via `RepoFsClient` and validate its summary counts.
pub fn check_test_summary_file<F>(
    fs: &F,
    path: &Path,
    min_passed: usize,
    max_ignored: usize,
) -> Result<TestSummary, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let bytes = match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(b) => b,
        _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    };
    let text = String::from_utf8_lossy(&bytes);
    parse_and_check_test_summary(&text, min_passed, max_ignored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_zero_passed_ignored_and_failed_summaries() {
        assert!(parse_and_check_test_summary("", 1, 0).is_err());
        assert!(parse_and_check_test_summary(
            "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
            1,
            0
        )
        .is_err());
        assert!(parse_and_check_test_summary(
            "test result: ok. 5 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n",
            1,
            0
        )
        .is_err());
        assert!(parse_and_check_test_summary(
            "test result: FAILED. 4 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n",
            1,
            0
        )
        .is_err());
    }

    #[test]
    fn accepts_executed_non_ignored_passing_suites() {
        let sample = "\
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
";
        let summary = parse_and_check_test_summary(sample, 1, 0).unwrap();
        assert_eq!(
            summary,
            TestSummary {
                suites: 2,
                passed: 7,
                failed: 0,
                ignored: 0,
            }
        );
    }
}
