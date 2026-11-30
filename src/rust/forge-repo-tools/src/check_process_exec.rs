//! Read-only guard preventing unapproved raw subprocess spawns outside
//! `UNIVERSAL_ADAPTERS`, `STREAMING_EXCEPTIONS`, and explicitly tracked
//! `LEGACY_DEBT` (port of `check_process_exec.py`, evolved for `forge-process`).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::rust_syntax::build_workspace_graph;
use forge_core::io_client::IoClient;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// One allowlisted subprocess spawn site: `(path relative to src/rust, max_count, reason)`.
pub type ProcessSiteEntry = (&'static str, usize, &'static str);

/// Universal process-execution `IoClient` adapters.
///
/// Only `forge-clients`'s host process adapter belongs here.
pub const UNIVERSAL_ADAPTERS: &[ProcessSiteEntry] = &[(
    "forge-clients/src/process/modules/system.rs",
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
        "forge-work-worker/src/runner/execute.rs",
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

/// Inlined bounded subprocess debt scheduled for Gen 2 migration onto `forge-process`
/// (empty after Gen 2 migration).
pub const LEGACY_DEBT: &[ProcessSiteEntry] = &[];

/// Result of running the process-exec guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessExecReport {
    pub files_scanned: usize,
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

fn is_strictly_cfg_test(cfg: &str) -> bool {
    cfg.split(" && ").any(|clause| {
        let compact: String = clause
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        if compact == "test" {
            return true;
        }
        let Some(inner) = compact
            .strip_prefix("all(")
            .and_then(|s| s.strip_suffix(')'))
        else {
            return false;
        };
        let mut depth = 0usize;
        let mut start = 0usize;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    if &inner[start..idx] == "test" {
                        return true;
                    }
                    start = idx + 1;
                }
                _ => {}
            }
        }
        &inner[start..] == "test"
    })
}

fn module_is_cfg_test(mod_path: &str, mod_decl_cfg: &BTreeMap<String, Option<String>>) -> bool {
    let segments: Vec<&str> = mod_path.split("::").collect();
    for cut in 2..=segments.len() {
        let prefix = segments[..cut].join("::");
        if let Some(Some(cfg)) = mod_decl_cfg.get(&prefix) {
            if is_strictly_cfg_test(cfg) {
                return true;
            }
        }
    }
    false
}

fn collect_cfg_test_only_files<F>(
    fs: &F,
    rust_root: &Path,
) -> Result<BTreeSet<String>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let graph = build_workspace_graph(fs, rust_root)?;
    let mut mod_decl_cfg: BTreeMap<String, Option<String>> = BTreeMap::new();
    for m in graph.modules.values() {
        for decl in &m.mods {
            mod_decl_cfg.insert(decl.declared.clone(), decl.cfg.clone());
        }
    }

    let mut file_status: BTreeMap<String, bool> = BTreeMap::new();
    for (mod_path, m) in &graph.modules {
        let test_only = module_is_cfg_test(mod_path, &mod_decl_cfg);
        file_status
            .entry(m.file.clone())
            .and_modify(|all_test| *all_test = *all_test && test_only)
            .or_insert(test_only);
    }

    Ok(file_status
        .into_iter()
        .filter_map(|(file, all_test)| all_test.then_some(file))
        .collect())
}

/// Scan `forge-*/{src,examples}/**/*.rs` and `forge-*/build.rs` under `rust_root`
/// via the `IoClient` port and enforce `UNIVERSAL_ADAPTERS`, `STREAMING_EXCEPTIONS`,
/// and `LEGACY_DEBT`.
pub fn check_process_exec<F>(fs: &F, rust_root: &Path) -> Result<ProcessExecReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let cfg_test_only_files = collect_cfg_test_only_files(fs, rust_root)?;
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

    let mut files_scanned = 0usize;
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
        files_scanned += 1;
        if cfg_test_only_files.contains(&rel_posix) {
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

    if files_scanned == 0 {
        errors.push(format!(
            "vacuous scan: 0 guarded Rust files scanned under {}",
            rust_root.display()
        ));
    }

    Ok(ProcessExecReport {
        files_scanned,
        seen,
        errors,
    })
}

#[cfg(test)]
#[path = "check_process_exec_test.rs"]
mod tests;
