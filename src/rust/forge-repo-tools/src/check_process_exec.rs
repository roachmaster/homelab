//! Read-only guard preventing unapproved raw `std::process::Command` spawns
//! outside allowlisted `IoClient` adapters and streaming process-group launchers
//! (port of `check_process_exec.py`).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::Path;

/// Canonical `IoClient` adapters and explicitly documented legacy/streaming exceptions:
/// `(path relative to src/rust, max_count, reason)`.
pub const ALLOWED_PROCESS_SITES: &[(&str, usize, &str)] = &[
    (
        "forge-work-worker/src/process_exec.rs",
        1,
        "canonical bounded process-exec IoClient adapter",
    ),
    (
        "forge-work-worker/src/bin/forge-attempt-checks.rs",
        1,
        "unprivileged PID-1 streaming check process with its own process group",
    ),
    (
        "forge-work-worker/src/runner.rs",
        1,
        "streaming coding-agent CLI launcher with process_group(0)",
    ),
    (
        "forge-work-worker/src/usage_composition.rs",
        1,
        "MetadataProcessFactory streaming launcher with uid/gid",
    ),
    (
        "forge-work-publication/src/delivery_ops.rs",
        1,
        "bounded streaming stdin/stdout actor launcher with process_group(0)",
    ),
    (
        "forge-work-publication/src/publication_checks.rs",
        1,
        "streaming verification log runner with process_group(0)",
    ),
    (
        "forge-work-publication/src/publication_clients.rs",
        1,
        "process_group(0) + terminate_and_reap launcher",
    ),
    (
        "forge-agent-driver/src/command_policy.rs",
        1,
        "standalone agent-driver CLI launcher",
    ),
    (
        "forge-jenkins/src/provisioning.rs",
        1,
        "Jenkins provisioning host helper",
    ),
    (
        "forge-jenkins/src/bin/forge-jenkins-client-token.rs",
        1,
        "CLI binary",
    ),
    (
        "forge-jenkins/src/bin/forge-jenkins-connect-github.rs",
        2,
        "CLI binary",
    ),
    (
        "forge-portal-release-actor/src/system.rs",
        1,
        "standalone release-actor system adapter",
    ),
    (
        "forge-ci-verifier/src/process.rs",
        1,
        "credential-free segregated candidate supervisor with bounded dual pipes",
    ),
    (
        "forge-ci-verifier/src/child.rs",
        2,
        "private namespace launcher and fixed executable lookup",
    ),
    (
        "forge-postgres/src/pg_fixture.rs",
        2,
        "PostgreSQL test fixture helper",
    ),
    (
        "forge-postgres/src/publication_composition.rs",
        1,
        "host composition root",
    ),
    (
        "forge-postgres/src/worker_composition.rs",
        1,
        "host composition root",
    ),
    (
        "forge-services/src/manager.rs",
        1,
        "standalone service manager CLI",
    ),
    (
        "forge-studio/src/artifact.rs",
        1,
        "standalone studio artifact helper",
    ),
    (
        "forge-doc-tools/src/process.rs",
        1,
        "bounded doc-tools subprocess IoClient adapter",
    ),
    (
        "forge-asset-cook/src/process.rs",
        1,
        "bounded asset-cook subprocess IoClient adapter",
    ),
    (
        "forge-repo-tools/src/process.rs",
        1,
        "bounded repo-tools subprocess IoClient adapter",
    ),
    (
        "forge-repo-tools/src/qa_driver.rs",
        2,
        "streaming headless browser QA driver with deadline and SIGTERM teardown",
    ),
];

/// Result of running the process-exec guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessExecReport {
    pub seen: BTreeMap<String, usize>,
    pub errors: Vec<String>,
}

impl ProcessExecReport {
    pub fn total_sites(&self) -> usize {
        self.seen.values().sum()
    }
}

/// Return the production slice of a Rust source file (everything before the first `#[cfg(test)]`).
pub fn production_slice(text: &str) -> &str {
    text.split_once("#[cfg(test)]")
        .map(|(head, _)| head)
        .unwrap_or(text)
}

fn count_command_new(text: &str) -> usize {
    let needle = ["Command", "::", "new"].concat();
    let bytes = text.as_bytes();
    let mut count = 0usize;
    let mut pos = 0usize;
    while let Some(idx) = text[pos..].find(needle.as_str()) {
        let start = pos + idx;
        let end = start + needle.len();
        let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let after_ok = end == bytes.len() || !is_word_byte(bytes[end]);
        if before_ok && after_ok {
            count += 1;
        }
        pos = end;
    }
    count
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Scan `forge-*/src/**/*.rs` under `rust_root` via the `IoClient` port and enforce `ALLOWED_PROCESS_SITES`.
pub fn check_process_exec<F>(fs: &F, rust_root: &Path) -> Result<ProcessExecReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let allowed: BTreeMap<&str, usize> = ALLOWED_PROCESS_SITES
        .iter()
        .map(|(path, max_count, _)| (*path, *max_count))
        .collect();

    let paths = match fs.execute(RepoFsRequest::WalkFiles {
        root: rust_root.to_path_buf(),
        skip_dirs: vec!["target".into(), ".git".into(), "node_modules".into()],
    })? {
        RepoFsResponse::Paths(p) => p,
        _ => return Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    };

    let mut seen = BTreeMap::new();
    let mut errors = Vec::new();
    for path in paths {
        let Ok(rel) = path.strip_prefix(rust_root) else {
            continue;
        };
        let rel_posix = rel.to_string_lossy().replace('\\', "/");
        if !rel_posix.starts_with("forge-") || !rel_posix.ends_with(".rs") {
            continue;
        }
        let mut parts = rel_posix.split('/');
        let _crate_dir = parts.next();
        if parts.next() != Some("src") {
            continue;
        }

        let bytes = match fs.execute(RepoFsRequest::ReadBytes(path))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        let text = String::from_utf8_lossy(&bytes);
        let count = count_command_new(production_slice(&text));
        if count == 0 {
            continue;
        }
        seen.insert(rel_posix.clone(), count);
        match allowed.get(rel_posix.as_str()) {
            None => errors.push(format!(
                "Unapproved raw {} ({count}x) in {rel_posix}; route through IoClient.",
                ["Command", "::", "new"].concat()
            )),
            Some(&max_count) if count > max_count => errors.push(format!(
                "Raw {} count grew in {rel_posix} ({count} > {max_count}); route new subprocesses through IoClient.",
                ["Command", "::", "new"].concat()
            )),
            Some(_) => {}
        }
    }

    Ok(ProcessExecReport { seen, errors })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_word_bounded_command_new_before_cfg_test() {
        let src = "fn f() { Command::new(\"git\"); MyCommand::new(\"x\"); Command::new_ex(); }\n#[cfg(test)]\nmod t { fn g() { Command::new(\"ls\"); } }";
        assert_eq!(count_command_new(production_slice(src)), 1);
    }
}
