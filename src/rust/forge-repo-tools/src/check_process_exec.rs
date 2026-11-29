//! Read-only guard preventing unapproved raw subprocess spawns outside
//! `UNIVERSAL_ADAPTERS`, `STREAMING_EXCEPTIONS`, and explicitly tracked
//! `LEGACY_DEBT` (port of `check_process_exec.py`, evolved for `forge-process`).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::Path;

/// One allowlisted subprocess spawn site: `(path relative to src/rust, max_count, reason)`.
pub type ProcessSiteEntry = (&'static str, usize, &'static str);

/// Universal process-execution `IoClient` adapters.
///
/// Only `forge-process`'s host adapter belongs here.
pub const UNIVERSAL_ADAPTERS: &[ProcessSiteEntry] = &[(
    "forge-process/src/system.rs",
    1,
    "universal bounded process-exec IoClient adapter",
)];

/// Streaming launchers (Gen 3 targets) and permanent OS/PID-1/example outliers.
pub const STREAMING_EXCEPTIONS: &[ProcessSiteEntry] = &[
    (
        "forge-work-worker/src/bin/forge-attempt-checks.rs",
        1,
        "permanent outlier: unprivileged PID-1 SignalFd subreaper",
    ),
    (
        "forge-ci-verifier/src/child.rs",
        2,
        "permanent outlier: private namespace launcher and fixed executable lookup",
    ),
    (
        "forge-ide-web-host/examples/loopback_fixture.rs",
        1,
        "permanent outlier: background example fixture",
    ),
    (
        "forge-work-worker/src/runner.rs",
        1,
        "Gen 3 streaming: coding-agent CLI launcher with process_group(0)",
    ),
    (
        "forge-work-worker/src/usage_composition.rs",
        1,
        "Gen 3 streaming: MetadataProcessFactory streaming launcher with uid/gid",
    ),
    (
        "forge-work-publication/src/publication_checks.rs",
        1,
        "Gen 3 streaming: verification log runner with process_group(0)",
    ),
    (
        "forge-ci-verifier/src/process.rs",
        1,
        "Gen 3 streaming: credential-free segregated candidate supervisor with bounded dual pipes",
    ),
];

/// Inlined bounded subprocess debt scheduled for Gen 2 migration onto `forge-process`.
pub const LEGACY_DEBT: &[ProcessSiteEntry] = &[
    (
        "forge-postgres/src/worker_composition.rs",
        1,
        "Gen 2 debt: inlined git command in worker composition",
    ),
    (
        "forge-postgres/src/publication_composition.rs",
        1,
        "Gen 2 debt: inlined git command in publication composition",
    ),
    (
        "forge-postgres/src/pg_fixture.rs",
        2,
        "Gen 2 debt: PostgreSQL test fixture helper pending pg-fixture feature gate",
    ),
    (
        "forge-jenkins/src/provisioning.rs",
        1,
        "Gen 2 debt: Jenkins provisioning host helper",
    ),
    (
        "forge-jenkins/src/bin/forge-jenkins-client-token.rs",
        1,
        "Gen 2 debt: Jenkins CLI binary",
    ),
    (
        "forge-jenkins/src/bin/forge-jenkins-connect-github.rs",
        2,
        "Gen 2 debt: Jenkins CLI binary",
    ),
    (
        "forge-work-publication/src/delivery_ops.rs",
        1,
        "Gen 2 debt: bounded actor launcher with process_group(0)",
    ),
    (
        "forge-work-publication/src/publication_clients.rs",
        1,
        "Gen 2 debt: process_group(0) + terminate_and_reap launcher",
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

fn count_word_bounded(text: &str, needle: &str) -> usize {
    let bytes = text.as_bytes();
    let mut count = 0usize;
    let mut pos = 0usize;
    while let Some(idx) = text[pos..].find(needle) {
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

fn count_raw_spawns(text: &str) -> usize {
    let command_new = ["Command", "::", "new"].concat();
    let alt_needles = [
        ["nix", "::", "unistd", "::", "fork"].concat(),
        ["nix", "::", "unistd", "::", "execv"].concat(),
        ["nix", "::", "unistd", "::", "execve"].concat(),
        ["nix", "::", "unistd", "::", "execvp"].concat(),
        ["nix", "::", "unistd", "::", "execvpe"].concat(),
        ["nix", "::", "unistd", "::", "fexecve"].concat(),
        ["libc", "::", "posix_spawn"].concat(),
        ["libc", "::", "posix_spawnp"].concat(),
    ];
    let mut total = count_word_bounded(text, command_new.as_str());
    for needle in &alt_needles {
        total += count_word_bounded(text, needle.as_str());
    }
    total
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_guarded_rust_file(rel_posix: &str) -> bool {
    if !rel_posix.starts_with("forge-") || !rel_posix.ends_with(".rs") {
        return false;
    }
    let mut parts = rel_posix.split('/');
    let _crate_dir = parts.next();
    matches!(parts.next(), Some("src" | "examples" | "build.rs"))
}

/// Scan `forge-*/{src,examples}/**/*.rs` and `forge-*/build.rs` under `rust_root`
/// via the `IoClient` port and enforce `UNIVERSAL_ADAPTERS`, `STREAMING_EXCEPTIONS`,
/// and `LEGACY_DEBT`.
pub fn check_process_exec<F>(fs: &F, rust_root: &Path) -> Result<ProcessExecReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut allowed: BTreeMap<&str, usize> = BTreeMap::new();
    for table in [UNIVERSAL_ADAPTERS, STREAMING_EXCEPTIONS, LEGACY_DEBT] {
        for &(path, max_count, _) in table {
            allowed.insert(path, max_count);
        }
    }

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
        if !is_guarded_rust_file(&rel_posix) {
            continue;
        }

        let bytes = match fs.execute(RepoFsRequest::ReadBytes(path))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        let text = String::from_utf8_lossy(&bytes);
        let count = count_raw_spawns(production_slice(&text));
        if count == 0 {
            continue;
        }
        seen.insert(rel_posix.clone(), count);
        match allowed.get(rel_posix.as_str()) {
            None => errors.push(format!(
                "Unapproved raw {} ({count}x) in {rel_posix}; route through forge-process IoClient.",
                ["Command", "::", "new"].concat()
            )),
            Some(&max_count) if count > max_count => errors.push(format!(
                "Raw {} count grew in {rel_posix} ({count} > {max_count}); route new subprocesses through forge-process IoClient.",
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
    fn counts_word_bounded_command_new_and_alt_apis_before_cfg_test() {
        let src = "fn f() { Command::new(\"git\"); MyCommand::new(\"x\"); Command::new_ex(); tokio::process::Command::new(\"ls\"); libc::posix_spawn(); }\n#[cfg(test)]\nmod t { fn g() { Command::new(\"ls\"); } }";
        assert_eq!(count_raw_spawns(production_slice(src)), 3);
    }

    #[test]
    fn universal_adapters_holds_only_forge_process_and_tables_are_disjoint() {
        assert_eq!(UNIVERSAL_ADAPTERS.len(), 1);
        assert_eq!(UNIVERSAL_ADAPTERS[0].0, "forge-process/src/system.rs");

        let mut seen = std::collections::BTreeSet::new();
        for table in [UNIVERSAL_ADAPTERS, STREAMING_EXCEPTIONS, LEGACY_DEBT] {
            for &(path, _, _) in table {
                assert!(seen.insert(path), "duplicate allowlist entry: {path}");
            }
        }
    }

    #[test]
    fn guarded_paths_include_src_examples_and_build_rs() {
        assert!(is_guarded_rust_file("forge-demo/src/lib.rs"));
        assert!(is_guarded_rust_file("forge-demo/examples/run.rs"));
        assert!(is_guarded_rust_file("forge-demo/build.rs"));
        assert!(!is_guarded_rust_file("forge-demo/tests/it.rs"));
    }
}
