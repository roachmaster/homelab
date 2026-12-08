//! Workspace and IDE portal formatting, UTF-8/LF, and strict YAML verification
//! (port of `style_check.py`).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::yaml_io::load_yaml_strict;
use forge_core::io_client::IoClient;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

forge_macros::render_template!(
    "authoring/forge-repo-tools/resources/style_check_policy.yaml",
    "authoring/forge-repo-tools/templates/guard_tables.tmpl",
    "authoring/forge-repo-tools/resources/guard_tables.schema.yaml",
);

/// Options controlling `fmt` / `fmt-check`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FmtOptions {
    pub check: bool,
    pub package: String,
    pub changed_only: bool,
    pub base_ref: String,
}

/// Summary from `portal-style-check`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalStyleReport {
    pub yaml_checked: usize,
    pub errors: Vec<String>,
}

fn decode_git_nul_paths(raw: &[u8], label: &str) -> Result<Vec<String>, RepoToolError> {
    let mut out = Vec::new();
    for entry in raw.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(entry).map_err(|_| {
            RepoToolError::Config(format!(
                "{label} returned unsupported non-UTF-8 path: {entry:?}"
            ))
        })?;
        out.push(text.to_string());
    }
    Ok(out)
}

/// Return existing changed/untracked `.rs` files under `src/rust/` relative to `repo_root`.
pub fn changed_rust_files<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    base_ref: &str,
) -> Result<Vec<PathBuf>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let is_range = base_ref.contains("..");
    let mut cmds: Vec<Vec<String>> = vec![vec![
        "diff".into(),
        "--name-only".into(),
        "--no-renames".into(),
        "-z".into(),
        base_ref.to_string(),
    ]];
    if !is_range {
        cmds.push(vec![
            "ls-files".into(),
            "--others".into(),
            "--exclude-standard".into(),
            "-z".into(),
        ]);
    }

    let mut changed = BTreeSet::new();
    for args in cmds {
        let mut req = RepoProcRequest::captured("git", args.clone());
        req.cwd = Some(repo_root.to_path_buf());
        let resp = proc.execute(req)?;
        if resp.exit_code != 0 {
            return Err(RepoToolError::Config(format!(
                "git command failed (git {}): {}",
                args.join(" "),
                resp.stderr_str().trim()
            )));
        }
        for path in decode_git_nul_paths(&resp.stdout, &format!("git {}", args.join(" ")))? {
            if path.starts_with("src/rust/") && path.ends_with(".rs") {
                changed.insert(path);
            }
        }
    }

    let mut files = Vec::new();
    for rel in changed {
        let full = repo_root.join(&rel);
        if matches!(
            fs.execute(RepoFsRequest::IsFile(full.clone()))?,
            RepoFsResponse::Bool(true)
        ) {
            files.push(full);
        }
    }
    Ok(files)
}

/// Run `cargo fmt` or `rustfmt --edition 2021` (when `changed_only` is true).
pub fn run_rust_fmt<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    opts: &FmtOptions,
) -> Result<String, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    if !opts.package.is_empty() && opts.changed_only {
        return Err(RepoToolError::Config(
            "PACKAGE and CHANGED_ONLY=1 cannot both be set".into(),
        ));
    }

    if opts.changed_only {
        let base_ref = if opts.base_ref.is_empty() {
            "HEAD"
        } else {
            opts.base_ref.as_str()
        };
        let files = changed_rust_files(fs, proc, repo_root, base_ref)?;
        if files.is_empty() {
            return Ok("fmt: no changed Rust files under src/rust/ — nothing to do.".into());
        }
        let mut args = vec!["--edition".to_string(), "2021".to_string()];
        if opts.check {
            args.push("--check".into());
        }
        for file in files {
            args.push(file.to_string_lossy().into_owned());
        }
        let mut req = RepoProcRequest::captured("rustfmt", args.clone());
        req.inherit_stdio = true;
        let resp = proc.execute(req)?;
        if resp.exit_code != 0 {
            return Err(RepoToolError::Process(format!(
                "rustfmt failed (exit {})",
                resp.exit_code
            )));
        }
        return Ok(format!("+ rustfmt {}", args.join(" ")));
    }

    let root = repo_root.join("src/rust");
    let peers = crate::workspaces::peers(fs, proc, &root)?;
    let manifests = match peers {
        Some(inventory) if opts.package.is_empty() => inventory.manifests,
        index => vec![crate::workspaces::manifest_for(
            index.as_ref(),
            &root,
            &opts.package,
        )?],
    };
    let mut invocations = Vec::new();
    for manifest in manifests {
        let mut args = vec![
            "fmt".to_string(),
            "--manifest-path".to_string(),
            manifest.to_string_lossy().into_owned(),
        ];
        if !opts.package.is_empty() {
            args.push("--package".into());
            args.push(opts.package.clone());
        } else {
            args.push("--all".into());
        }
        if opts.check {
            args.push("--".into());
            args.push("--check".into());
        }
        let mut req = RepoProcRequest::captured("cargo", args.clone());
        req.inherit_stdio = true;
        let resp = proc.execute(req)?;
        if resp.exit_code != 0 {
            return Err(RepoToolError::Process(format!(
                "cargo fmt failed (exit {})",
                resp.exit_code
            )));
        }
        invocations.push(format!("+ cargo {}", args.join(" ")));
    }
    Ok(invocations.join("\n"))
}

/// Read-only UTF-8, NUL-byte, LF line-ending, and strict JSON/YAML parse check.
pub fn check_yaml_and_json_files<F>(
    fs: &F,
    repo_root: &Path,
    rel_paths: &[&str],
) -> Result<(usize, Vec<String>), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut checked = 0usize;
    let mut errors = Vec::new();
    for &rel in rel_paths {
        let full = repo_root.join(rel);
        if !matches!(
            fs.execute(RepoFsRequest::IsFile(full.clone()))?,
            RepoFsResponse::Bool(true)
        ) {
            continue;
        }
        checked += 1;
        let raw = match fs.execute(RepoFsRequest::ReadBytes(full))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        if raw.contains(&0) {
            errors.push(format!("{rel}: contains NUL byte"));
            continue;
        }
        if raw.windows(2).any(|w| w == b"\r\n") {
            errors.push(format!(
                "{rel}: contains CRLF line endings (expected Unix LF)"
            ));
        }
        let text = match std::str::from_utf8(&raw) {
            Ok(t) => t,
            Err(e) => {
                errors.push(format!("{rel}: invalid UTF-8: {e}"));
                continue;
            }
        };
        if rel.ends_with(".json") {
            if let Err(e) = serde_json::from_str::<serde_json::Value>(text) {
                errors.push(format!("{rel}: parse error: {e}"));
            }
        } else if let Err(e) = load_yaml_strict(text) {
            errors.push(format!("{rel}: parse error: {e}"));
        }
    }
    Ok((checked, errors))
}

/// Run the full portal style check (Rust `rustfmt --check` + strict YAML/LF/UTF-8 check).
pub fn run_portal_style_check<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
) -> Result<PortalStyleReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    run_rust_fmt(
        fs,
        proc,
        repo_root,
        &FmtOptions {
            check: true,
            ..FmtOptions::default()
        },
    )?;
    let (yaml_checked, errors) = check_yaml_and_json_files(fs, repo_root, YAML_PORTAL_FILES)?;
    Ok(PortalStyleReport {
        yaml_checked,
        errors,
    })
}
