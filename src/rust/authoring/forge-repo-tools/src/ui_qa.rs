//! Headless Forge browser QA orchestration, source fingerprinting, and sanitized report
//! generation wired through injected `IoClient` ports (port of `ui_qa.py`).

use crate::error::RepoToolError;
use crate::ports::{
    QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse,
};
use crate::ui_tools::{build_ui_assets, cook_game_assets};
use crate::workspaces::{manifest_for, peers};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const QA_STAGES: [&str; 4] = [
    "prerequisites",
    "generated-assets",
    "agent-and-fixture",
    "browser-journeys",
];

/// Source tree fingerprint covering HEAD revision, dirty state, and every tracked/untracked file's bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFingerprint {
    pub revision: Option<String>,
    pub dirty: Option<bool>,
    pub source_sha256: Option<String>,
}

impl SourceFingerprint {
    pub fn unknown() -> Self {
        Self {
            revision: None,
            dirty: None,
            source_sha256: None,
        }
    }
}

/// One stage record inside `run.json` and `run.md`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QaStageRecord {
    pub id: String,
    pub status: String,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_category: Option<String>,
}

/// Sanitized QA run report (fixed stage names, statuses, durations, and source hashes only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QaReport {
    pub schema_version: u32,
    pub status: String,
    pub source: SourceFingerprint,
    pub stages: Vec<QaStageRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_after: Option<SourceFingerprint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_consistency: Option<String>,
}

/// Hash source paths and bytes (tracked + non-ignored untracked), never ignored build output.
pub fn fingerprint_source<F, P>(fs: &F, proc: &P, repository: &Path) -> SourceFingerprint
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    match try_fingerprint_source(fs, proc, repository) {
        Ok(fp) => fp,
        Err(_) => SourceFingerprint::unknown(),
    }
}

fn try_fingerprint_source<F, P>(
    fs: &F,
    proc: &P,
    repository: &Path,
) -> Result<SourceFingerprint, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut head_req = RepoProcRequest::captured("git", vec!["rev-parse".into(), "HEAD".into()]);
    head_req.cwd = Some(repository.to_path_buf());
    let head_resp = proc.execute(head_req)?;
    if head_resp.exit_code != 0 {
        return Err(RepoToolError::Process("git rev-parse HEAD failed".into()));
    }
    let head = head_resp.stdout_str().trim().to_string();
    if !(head.len() == 40 || head.len() == 64)
        || !head.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(RepoToolError::Parse("invalid git revision".into()));
    }

    let mut status_req = RepoProcRequest::captured(
        "git",
        vec![
            "status".into(),
            "--porcelain".into(),
            "--untracked-files=all".into(),
        ],
    );
    status_req.cwd = Some(repository.to_path_buf());
    let status_resp = proc.execute(status_req)?;
    if status_resp.exit_code != 0 {
        return Err(RepoToolError::Process("git status failed".into()));
    }
    let dirty = !status_resp.stdout.is_empty();

    let mut ls_req = RepoProcRequest::captured(
        "git",
        vec![
            "ls-files".into(),
            "-z".into(),
            "--cached".into(),
            "--others".into(),
            "--exclude-standard".into(),
        ],
    );
    ls_req.cwd = Some(repository.to_path_buf());
    let ls_resp = proc.execute(ls_req)?;
    if ls_resp.exit_code != 0 {
        return Err(RepoToolError::Process("git ls-files failed".into()));
    }

    let mut unique_paths: BTreeSet<Vec<u8>> = BTreeSet::new();
    for entry in ls_resp.stdout.split(|&b| b == 0) {
        if !entry.is_empty() {
            unique_paths.insert(entry.to_vec());
        }
    }

    let mut digest = Sha256::new();
    for raw in unique_paths {
        let rel = std::str::from_utf8(&raw)
            .map_err(|_| RepoToolError::Parse("non-UTF-8 path in git ls-files".into()))?;
        let full = repository.join(rel);
        digest.update((raw.len() as u64).to_be_bytes());
        digest.update(&raw);
        let is_sym = matches!(
            fs.execute(RepoFsRequest::IsSymlink(full.clone()))?,
            RepoFsResponse::Bool(true)
        );
        let data = if is_sym {
            digest.update(b"symlink\0");
            match fs.execute(RepoFsRequest::ReadLink(full))? {
                RepoFsResponse::Path(p) => p.to_string_lossy().into_owned().into_bytes(),
                _ => return Err(RepoToolError::Io("unexpected ReadLink response".into())),
            }
        } else if matches!(
            fs.execute(RepoFsRequest::IsFile(full.clone()))?,
            RepoFsResponse::Bool(true)
        ) {
            digest.update(b"file\0");
            match fs.execute(RepoFsRequest::ReadBytes(full))? {
                RepoFsResponse::Bytes(b) => b,
                _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
            }
        } else {
            digest.update(b"missing\0");
            Vec::new()
        };
        digest.update(Sha256::digest(&data));
    }

    let hash_bytes = digest.finalize();
    let mut hex = String::with_capacity(64);
    for b in hash_bytes {
        hex.push_str(&format!("{b:02x}"));
    }

    Ok(SourceFingerprint {
        revision: Some(head),
        dirty: Some(dirty),
        source_sha256: Some(hex),
    })
}

/// Write sanitized `run.json` and `run.md` reports into `output`.
pub fn save_qa_report<F>(fs: &F, output: &Path, report: &QaReport) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut json_text =
        serde_json::to_string_pretty(report).map_err(|e| RepoToolError::Parse(e.to_string()))?;
    json_text.push('\n');
    fs.execute(RepoFsRequest::WriteBytes {
        path: output.join("run.json"),
        bytes: json_text.into_bytes(),
    })?;

    let rev = report.source.revision.as_deref().unwrap_or("unknown");
    let dirty = match report.source.dirty {
        Some(true) => "True",
        Some(false) => "False",
        None => "None",
    };
    let sha = report.source.source_sha256.as_deref().unwrap_or("unknown");
    let consistency = report.source_consistency.as_deref().unwrap_or("pending");

    let mut lines = vec![
        "# Forge headless QA".to_string(),
        String::new(),
        format!("Status: **{}**", report.status),
        String::new(),
        format!("Revision: `{rev}`; dirty: `{dirty}`."),
        format!("Source SHA-256: `{sha}`."),
        String::new(),
        "| Stage | Status | Duration (ms) |".to_string(),
        "| --- | --- | ---: |".to_string(),
    ];
    for stage in &report.stages {
        lines.push(format!(
            "| {} | {} | {} |",
            stage.id, stage.status, stage.duration_ms
        ));
    }
    lines.push(String::new());
    lines.push(format!("Source consistency: **{consistency}**."));
    for stage in &report.stages {
        if let Some(cat) = &stage.failure_category {
            lines.push(format!("Driver outcome: **{cat}**."));
        }
    }
    lines.push(String::new());
    lines.push(
        "[Browser scenario report](browser/summary.md) is available only if the driver started."
            .to_string(),
    );
    lines.push(
        "Build/preflight failures are not browser failures or passes. No installation is automatic."
            .to_string(),
    );
    lines.push(
        "Raw subprocess output, credentials, network traces and browser storage are not artifacts."
            .to_string(),
    );
    if report.status == "failed" {
        lines.push(String::new());
        lines.push(
            "Consult the failed stage and local command output. Browser failures include only"
                .to_string(),
        );
        lines.push(
            "allowlisted diagnostics and, when safely capturable, a masked fixture screenshot."
                .to_string(),
        );
    }
    let mut md = lines.join("\n");
    md.push('\n');
    fs.execute(RepoFsRequest::WriteBytes {
        path: output.join("run.md"),
        bytes: md.into_bytes(),
    })?;
    Ok(())
}

fn check_prerequisites<F>(fs: &F, browser_dir: &Path) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    for exe in ["cargo", "node", "git"] {
        match fs.execute(RepoFsRequest::FindExecutable(exe.into()))? {
            RepoFsResponse::OptPath(Some(_)) => {}
            _ => return Err(RepoToolError::Config("missing prerequisite".into())),
        }
    }
    let pw_pkg = browser_dir.join("node_modules/@playwright/test/package.json");
    if !matches!(
        fs.execute(RepoFsRequest::IsFile(pw_pkg))?,
        RepoFsResponse::Bool(true)
    ) {
        return Err(RepoToolError::Config(
            "missing locked browser dependency".into(),
        ));
    }
    Ok(())
}

fn build_endpoints<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
) -> Result<(PathBuf, PathBuf), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let inventory = peers(fs, proc, rust_root)?;
    let agent = manifest_for(inventory.as_ref(), rust_root, "forge-agent")?;
    let portal = manifest_for(inventory.as_ref(), rust_root, "forge-portal-web")?;
    for args in [
        vec![
            "build".into(),
            "--manifest-path".into(),
            agent.display().to_string(),
            "--offline".into(),
            "--locked".into(),
            "-p".into(),
            "forge-agent".into(),
            "--bin".into(),
            "forge-agent".into(),
        ],
        vec![
            "build".into(),
            "--manifest-path".into(),
            portal.display().to_string(),
            "--offline".into(),
            "--locked".into(),
            "-p".into(),
            "forge-portal-web".into(),
            "--features".into(),
            "host,playtest-mount,studio-mount".into(),
            "--example".into(),
            "loopback_fixture".into(),
        ],
    ] {
        let mut req = RepoProcRequest::captured("cargo", args);
        req.inherit_stdio = true;
        let resp = proc.execute(req)?;
        if resp.exit_code != 0 {
            return Err(RepoToolError::Process("endpoint build failed".into()));
        }
    }

    let suffix = if cfg!(windows) { ".exe" } else { "" };
    if let Some(inventory) = inventory {
        return Ok((
            inventory.targets[&agent].join(format!("debug/forge-agent{suffix}")),
            inventory.targets[&portal].join(format!("debug/examples/loopback_fixture{suffix}")),
        ));
    }
    let meta_resp = proc.execute(RepoProcRequest::captured(
        "cargo",
        vec![
            "metadata".into(),
            "--manifest-path".into(),
            agent.display().to_string(),
            "--offline".into(),
            "--locked".into(),
            "--format-version".into(),
            "1".into(),
            "--no-deps".into(),
        ],
    ))?;
    if meta_resp.exit_code != 0 {
        return Err(RepoToolError::Process("cargo metadata failed".into()));
    }
    let meta: Value = serde_json::from_str(&meta_resp.stdout_str())
        .map_err(|e| RepoToolError::Parse(e.to_string()))?;
    let target = PathBuf::from(
        meta["target_directory"]
            .as_str()
            .ok_or_else(|| RepoToolError::Parse("missing target_directory".into()))?,
    );
    Ok((
        target.join(format!("debug/forge-agent{suffix}")),
        target.join(format!("debug/examples/loopback_fixture{suffix}")),
    ))
}

fn finalize_source<F, P>(
    fs: &F,
    proc: &P,
    repository: &Path,
    output: &Path,
    report: &mut QaReport,
) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let after = fingerprint_source(fs, proc, repository);
    let consistency = if report.source.source_sha256.is_none() || after.source_sha256.is_none() {
        "unverified"
    } else if report.source != after {
        "changed"
    } else {
        "unchanged"
    };
    report.source_after = Some(after);
    report.source_consistency = Some(consistency.to_string());
    if consistency != "unchanged" {
        report.status = "failed".to_string();
    }
    save_qa_report(fs, output, report)
}

/// Outcome of `run_qa`.
#[derive(Clone, Debug)]
pub struct QaRunOutcome {
    pub exit_code: i32,
    pub output_dir: PathBuf,
    pub report: QaReport,
    pub message: String,
}

/// Execute all 4 headless QA stages and write sanitized reports into `output`.
pub fn run_qa<F, P, D>(
    fs: &F,
    proc: &P,
    driver: &D,
    repo_root: &Path,
    output: &Path,
) -> Result<QaRunOutcome, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
    D: IoClient<Request = QaDriverRequest, Response = QaDriverOutcome, Error = RepoToolError>,
{
    let rust_root = repo_root.join("src/rust");
    let browser_dir = rust_root.join("applications/forge-portal-web/tests/browser");

    let mut report = QaReport {
        schema_version: 1,
        status: "running".into(),
        source: fingerprint_source(fs, proc, repo_root),
        stages: QA_STAGES
            .iter()
            .map(|id| QaStageRecord {
                id: (*id).to_string(),
                status: "not_run".into(),
                duration_ms: 0,
                failure_category: None,
            })
            .collect(),
        source_after: None,
        source_consistency: None,
    };
    save_qa_report(fs, output, &report)?;

    let mut assets: Option<PathBuf> = None;
    let mut endpoints: Option<(PathBuf, PathBuf)> = None;

    for idx in 0..report.stages.len() {
        let stage_id = report.stages[idx].id.clone();
        report.stages[idx].status = "running".into();
        save_qa_report(fs, output, &report)?;
        let started = Instant::now();

        let stage_res: Result<(), (Option<&'static str>, RepoToolError)> = match stage_id.as_str() {
            "prerequisites" => check_prerequisites(fs, &browser_dir).map_err(|e| (None, e)),
            "generated-assets" => match build_ui_assets(fs, proc, &rust_root) {
                Ok((a, _)) => {
                    match cook_game_assets(fs, proc, &rust_root, Some(&a.join("game-assets")), None)
                    {
                        Ok(_) => {
                            assets = Some(a);
                            Ok(())
                        }
                        Err(e) => Err((None, e)),
                    }
                }
                Err(e) => Err((None, e)),
            },
            "agent-and-fixture" => match build_endpoints(fs, proc, &rust_root) {
                Ok(ep) => {
                    endpoints = Some(ep);
                    Ok(())
                }
                Err(e) => Err((None, e)),
            },
            _ => {
                let Some(assets_dir) = assets.clone() else {
                    return Err(RepoToolError::Config("missing generated assets".into()));
                };
                let Some((agent, fixture)) = endpoints.clone() else {
                    return Err(RepoToolError::Config("missing endpoints".into()));
                };
                let mut env_overrides = BTreeMap::new();
                env_overrides.insert("FORGE_UI_BROWSER_CHANNEL".into(), "chrome".into());
                env_overrides.insert("FORGE_UI_QA_FAILURE_SCREENSHOT".into(), "1".into());
                env_overrides.insert(
                    "FORGE_UI_QA_REVISION".into(),
                    report.source.revision.clone().unwrap_or_default(),
                );
                env_overrides.insert(
                    "FORGE_UI_QA_SOURCE_SHA256".into(),
                    report.source.source_sha256.clone().unwrap_or_default(),
                );
                env_overrides.insert(
                    "FORGE_UI_QA_DIRTY".into(),
                    match report.source.dirty {
                        Some(true) => "true",
                        Some(false) => "false",
                        None => "unknown",
                    }
                    .into(),
                );
                let req = QaDriverRequest {
                    script: browser_dir.join("journey.mjs"),
                    assets: assets_dir,
                    agent,
                    fixture,
                    browser_output: output.join("browser"),
                    env_overrides,
                    timeout_secs: 300,
                };
                match driver.execute(req) {
                    Ok(QaDriverOutcome::Passed) => {
                        let res_path = output.join("browser/result.json");
                        match fs.execute(RepoFsRequest::ReadBytes(res_path)) {
                            Ok(RepoFsResponse::Bytes(b)) => {
                                let ok = serde_json::from_slice::<Value>(&b)
                                    .ok()
                                    .and_then(|v| {
                                        v.get("status")
                                            .and_then(Value::as_str)
                                            .map(|s| s == "passed")
                                    })
                                    .unwrap_or(false);
                                if ok {
                                    Ok(())
                                } else {
                                    Err((
                                        None,
                                        RepoToolError::Violation(
                                            "browser result missing success".into(),
                                        ),
                                    ))
                                }
                            }
                            Ok(_) => Err((None, RepoToolError::Io("unexpected response".into()))),
                            Err(e) => Err((None, e)),
                        }
                    }
                    Ok(fail_outcome) => Err((
                        fail_outcome.failure_category(),
                        RepoToolError::Process("browser driver failed".into()),
                    )),
                    Err(e) => Err((None, e)),
                }
            }
        };

        report.stages[idx].duration_ms = started.elapsed().as_millis() as u64;
        match stage_res {
            Ok(()) => {
                report.stages[idx].status = "passed".into();
            }
            Err((category, _)) => {
                report.stages[idx].status = "failed".into();
                report.stages[idx].failure_category = category.map(String::from);
                report.status = "failed".into();
            }
        }
        save_qa_report(fs, output, &report)?;

        if report.status == "failed" {
            finalize_source(fs, proc, repo_root, output, &mut report)?;
            return Ok(QaRunOutcome {
                exit_code: 1,
                output_dir: output.to_path_buf(),
                report,
                message: format!(
                    "QA failed at {stage_id}; see run.md and prerequisite documentation."
                ),
            });
        }
    }

    report.status = "passed".into();
    finalize_source(fs, proc, repo_root, output, &mut report)?;
    if report.status != "passed" {
        return Ok(QaRunOutcome {
            exit_code: 1,
            output_dir: output.to_path_buf(),
            report,
            message:
                "QA source changed or could not be verified; run again from a stable checkout."
                    .into(),
        });
    }

    Ok(QaRunOutcome {
        exit_code: 0,
        output_dir: output.to_path_buf(),
        report,
        message:
            "PASS: headless QA build and all browser scenarios; see run.md and browser/summary.md."
                .into(),
    })
}
