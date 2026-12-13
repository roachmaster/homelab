//! Stage-1 static credential parity guard between production Rust credential
//! loaders (`CREDENTIALS_DIRECTORY`) and systemd `LoadCredential=` unit files.
//!
//! Enforces strict bidirectional parity:
//! - Code -> Unit: every non-drop-in credential loaded by a binary in non-test
//!   code must have a matching `LoadCredential=` in its systemd `.service` unit
//!   (prevents the HIST-20261211-03 `coding-worker.token` 403 failure mode).
//! - Unit -> Code: every `LoadCredential=` declared in a systemd `.service` unit
//!   must be loaded by its `ExecStart=` binary in non-test code (prevents dead
//!   or misspelled credentials like legacy `forge.token`).

pub mod ast_scan;

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use ast_scan::{scan_binary_credentials, BinaryCredentialSurface};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Explicitly optional operator drop-in credentials that binaries accept via
/// `Option<String>` when present, without requiring a default unit declaration.
/// Required credentials (non-`Option` loaders) can never be exempted here.
const OPTIONAL_DROP_IN_CREDENTIALS: &[(&str, &str)] = &[
    ("forge-runner", "task-submit.token"),
    ("forge-runner", "task-control.token"),
    ("forge-coding-worker", "runner.token"),
];

const FORBIDDEN_UNBOUND_FETCH_TOKEN: &str = "mac-node-artifact-fetch.token";

/// One bidirectional credential parity finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CredentialParityFinding {
    pub code: String,
    pub unit: String,
    pub binary: String,
    pub credential: String,
    pub message: String,
}

/// Summary for one checked systemd unit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnitParitySummary {
    pub unit: String,
    pub binary: String,
    pub declared_credentials: Vec<String>,
    pub code_loaded_credentials: Vec<String>,
}

/// Machine-readable report produced by `check_credential_parity`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CredentialParityReport {
    pub rust_files_scanned: usize,
    pub units_scanned: usize,
    pub units: Vec<UnitParitySummary>,
    pub findings: Vec<CredentialParityFinding>,
}

impl CredentialParityReport {
    pub fn is_ok(&self) -> bool {
        self.findings.is_empty()
    }
}

#[derive(Clone, Debug)]
struct ParsedUnit {
    rel_path: String,
    binary: Option<String>,
    credentials: Vec<String>,
}

fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsDir(path.to_path_buf()))? {
        RepoFsResponse::Bool(b) => Ok(b),
        _ => Err(RepoToolError::Io("unexpected IsDir response".into())),
    }
}

fn read_utf8<F>(fs: &F, path: &Path) -> Result<String, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(bytes) => String::from_utf8(bytes)
            .map_err(|e| RepoToolError::Parse(format!("UTF-8 error in {}: {e}", path.display()))),
        _ => Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    }
}

fn walk_files<F>(fs: &F, root: &Path) -> Result<Vec<PathBuf>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::WalkFiles {
        root: root.to_path_buf(),
        skip_dirs: vec!["target".into(), ".git".into(), "node_modules".into()],
    })? {
        RepoFsResponse::Paths(paths) => Ok(paths),
        _ => Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    }
}

fn resolve_roots<F>(fs: &F, root: &Path) -> Result<(PathBuf, PathBuf), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let nested_rust = root.join("src/rust");
    if is_dir(fs, &nested_rust)? {
        return Ok((root.to_path_buf(), nested_rust));
    }
    if root.file_name().and_then(|n| n.to_str()) == Some("rust") {
        if let Some(repo) = root.parent().and_then(Path::parent) {
            if is_dir(fs, root)? {
                return Ok((repo.to_path_buf(), root.to_path_buf()));
            }
        }
    }
    Err(RepoToolError::Violation(format!(
        "vacuous scan: expected repository root containing src/rust under {}",
        root.display()
    )))
}

/// Run the Stage-1 bidirectional credential parity guard against `root`.
pub fn check_credential_parity<F>(
    fs: &F,
    root: &Path,
) -> Result<CredentialParityReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let (repo_root, rust_root) = resolve_roots(fs, root)?;
    let deploy_dir = repo_root.join("src/resources/deploy/mission-control");
    if !is_dir(fs, &deploy_dir)? {
        return Err(RepoToolError::Violation(format!(
            "vacuous scan: missing systemd unit directory {}",
            deploy_dir.display()
        )));
    }

    let (rust_files_scanned, surfaces) = scan_binary_credentials(fs, &rust_root)?;
    if rust_files_scanned == 0 {
        return Err(RepoToolError::Violation(format!(
            "vacuous scan: no production Rust source files under {}",
            rust_root.display()
        )));
    }

    let mut service_paths: Vec<PathBuf> = walk_files(fs, &deploy_dir)?
        .into_iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("service"))
        .collect();
    service_paths.sort();

    if service_paths.is_empty() {
        return Err(RepoToolError::Violation(format!(
            "vacuous scan: no systemd .service units under {}",
            deploy_dir.display()
        )));
    }

    let mut findings = Vec::new();
    let mut unit_summaries = Vec::new();

    for path in &service_paths {
        let rel = path
            .strip_prefix(&repo_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.display().to_string());
        let raw = read_utf8(fs, path)?;
        let parsed = parse_service_unit(&rel, &raw, &mut findings);
        let Some(binary) = parsed.binary.clone() else {
            continue;
        };

        let Some(surface) = surfaces.get(&binary) else {
            // Non-Forge helper binaries (e.g. ssh, systemd-socket-proxyd) must not carry
            // unexplained LoadCredential= declarations.
            for cred in &parsed.credentials {
                findings.push(CredentialParityFinding {
                    code: "unused_load_credential".into(),
                    unit: rel.clone(),
                    binary: binary.clone(),
                    credential: cred.clone(),
                    message: format!(
                        "unit {rel} declares LoadCredential={cred} for non-Forge binary `{binary}` with no tracked Rust credential loader"
                    ),
                });
            }
            continue;
        };

        compare_unit_and_binary(&parsed, &binary, surface, &mut findings);
        unit_summaries.push(UnitParitySummary {
            unit: rel,
            binary,
            declared_credentials: parsed.credentials,
            code_loaded_credentials: surface.loaded.iter().map(|c| c.name.clone()).collect(),
        });
    }

    Ok(CredentialParityReport {
        rust_files_scanned,
        units_scanned: service_paths.len(),
        units: unit_summaries,
        findings,
    })
}

fn parse_service_unit(
    rel_path: &str,
    raw: &str,
    findings: &mut Vec<CredentialParityFinding>,
) -> ParsedUnit {
    let mut binary: Option<String> = None;
    let mut credentials: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(exec) = trimmed.strip_prefix("ExecStart=") {
            let exec_trimmed = exec.trim().trim_start_matches(['-', '@', '+', '!']);
            if let Some(first_word) = exec_trimmed.split_whitespace().next() {
                let basename = Path::new(first_word)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(first_word);
                if !basename.is_empty() {
                    binary = Some(basename.to_string());
                }
            }
            continue;
        }
        let cred_val = trimmed
            .strip_prefix("LoadCredential=")
            .or_else(|| trimmed.strip_prefix("LoadCredentialEncrypted="));
        if let Some(val) = cred_val {
            let bin_label = binary.clone().unwrap_or_else(|| "<unknown>".into());
            let Some((name, source)) = val.split_once(':') else {
                findings.push(CredentialParityFinding {
                    code: "malformed_load_credential".into(),
                    unit: rel_path.to_string(),
                    binary: bin_label,
                    credential: val.to_string(),
                    message: format!(
                        "unit {rel_path} has malformed LoadCredential line `{trimmed}` (expected name:path)"
                    ),
                });
                continue;
            };
            let name = name.trim();
            let source = source.trim();
            if name.is_empty() || source.is_empty() {
                findings.push(CredentialParityFinding {
                    code: "malformed_load_credential".into(),
                    unit: rel_path.to_string(),
                    binary: bin_label,
                    credential: name.to_string(),
                    message: format!("unit {rel_path} has empty name or path in `{trimmed}`"),
                });
                continue;
            }
            if name == FORBIDDEN_UNBOUND_FETCH_TOKEN {
                findings.push(CredentialParityFinding {
                    code: "forbidden_unbound_credential".into(),
                    unit: rel_path.to_string(),
                    binary: bin_label.clone(),
                    credential: name.to_string(),
                    message: format!(
                        "unit {rel_path} declares forbidden unbound `{FORBIDDEN_UNBOUND_FETCH_TOKEN}`; only per-role `mac-node-artifact-fetch.<role>.token` files are permitted"
                    ),
                });
            }
            if !seen.insert(name.to_string()) {
                findings.push(CredentialParityFinding {
                    code: "duplicate_load_credential".into(),
                    unit: rel_path.to_string(),
                    binary: bin_label,
                    credential: name.to_string(),
                    message: format!("unit {rel_path} declares duplicate LoadCredential `{name}`"),
                });
            } else {
                credentials.push(name.to_string());
            }
        }
    }

    ParsedUnit {
        rel_path: rel_path.to_string(),
        binary,
        credentials,
    }
}

fn is_optional_drop_in_credential(binary: &str, cred_name: &str) -> bool {
    OPTIONAL_DROP_IN_CREDENTIALS
        .iter()
        .any(|&(b, c)| b == binary && c == cred_name)
}

fn compare_unit_and_binary(
    unit: &ParsedUnit,
    binary: &str,
    surface: &BinaryCredentialSurface,
    findings: &mut Vec<CredentialParityFinding>,
) {
    let declared_set: BTreeSet<&str> = unit.credentials.iter().map(String::as_str).collect();
    let loaded_set: BTreeSet<&str> = surface.loaded.iter().map(|c| c.name.as_str()).collect();

    // Direction 1 (Code -> Unit): every code-loaded credential must be declared in the unit
    // unless explicitly marked as an optional drop-in AND loaded optionally (`Option<_>`).
    for cred in &surface.loaded {
        if !cred.required && is_optional_drop_in_credential(binary, &cred.name) {
            continue;
        }
        if !declared_set.contains(cred.name.as_str()) {
            findings.push(CredentialParityFinding {
                code: "missing_load_credential".into(),
                unit: unit.rel_path.clone(),
                binary: binary.to_string(),
                credential: cred.name.clone(),
                message: format!(
                    "binary `{binary}` loads credential `{}` in {}::{} ({}) but {} has no matching LoadCredential={}:...",
                    cred.name,
                    cred.source_file,
                    cred.loader_fn,
                    if cred.required { "required" } else { "scoped" },
                    unit.rel_path,
                    cred.name
                ),
            });
        }
    }

    // Direction 2 (Unit -> Code): every LoadCredential= in the unit must be loaded by the binary
    // either directly or via a dynamic role-bound pattern.
    for declared in &unit.credentials {
        if declared == FORBIDDEN_UNBOUND_FETCH_TOKEN {
            continue;
        }
        let exact_match = loaded_set.contains(declared.as_str());
        let dynamic_match = surface.dynamic_patterns.iter().any(|p| p.matches(declared));
        if !exact_match && !dynamic_match {
            findings.push(CredentialParityFinding {
                code: "unused_load_credential".into(),
                unit: unit.rel_path.clone(),
                binary: binary.to_string(),
                credential: declared.clone(),
                message: format!(
                    "unit {} declares LoadCredential={} but binary `{}` ({}) never loads `{}` in non-#[cfg(test)] code",
                    unit.rel_path, declared, binary, surface.bin_file, declared
                ),
            });
        }
    }
}
