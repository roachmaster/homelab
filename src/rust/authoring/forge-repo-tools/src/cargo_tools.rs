//! Safe Make cargo helpers: POSIX shell-word tokenization (`shlex.split` equivalent)
//! and single-target release assembly emission (port of `cargo_tools.py`).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::workspaces::{manifest_for, peers};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Options controlling `cargo_tools` subcommands (`run`, `session`, `template`, `ide`, `remote`, `agent`, `asm`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoHelperOptions {
    pub args_raw: String,
    pub package: String,
    pub asm_target: String,
    pub features: String,
    pub all_features: bool,
    pub no_default_features: bool,
    pub native: bool,
}

impl Default for CargoHelperOptions {
    fn default() -> Self {
        Self {
            args_raw: "--help".into(),
            package: String::new(),
            asm_target: "lib".into(),
            features: String::new(),
            all_features: false,
            no_default_features: false,
            native: false,
        }
    }
}

/// POSIX shell-word splitter (quotes and escapes only; no shell expansion, pipes, or substitution).
pub fn split_shell_words(input: &str) -> Result<Vec<String>, RepoToolError> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch.is_whitespace() {
            if in_word {
                words.push(std::mem::take(&mut current));
                in_word = false;
            }
            continue;
        }
        in_word = true;
        match ch {
            '\'' => {
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(c);
                }
                if !closed {
                    return Err(RepoToolError::Config(
                        "unterminated single quote in ARGS".into(),
                    ));
                }
            }
            '"' => {
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '"' {
                        closed = true;
                        break;
                    }
                    if c == '\\' {
                        match chars.peek().copied() {
                            Some(esc @ ('"' | '\\' | '$' | '`' | '\n')) => {
                                chars.next();
                                if esc != '\n' {
                                    current.push(esc);
                                }
                            }
                            Some(_) => {
                                current.push('\\');
                            }
                            None => break,
                        }
                    } else {
                        current.push(c);
                    }
                }
                if !closed {
                    return Err(RepoToolError::Config(
                        "unterminated double quote in ARGS".into(),
                    ));
                }
            }
            '\\' => match chars.next() {
                Some('\n') => {}
                Some(esc) => current.push(esc),
                None => {
                    return Err(RepoToolError::Config(
                        "trailing backslash escape in ARGS".into(),
                    ));
                }
            },
            other => current.push(other),
        }
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

/// Validate and construct Cargo feature selection flags.
pub fn feature_args(
    all_features: bool,
    no_default_features: bool,
    features: &str,
) -> Result<Vec<String>, RepoToolError> {
    if all_features && (no_default_features || !features.is_empty()) {
        return Err(RepoToolError::Config(
            "ALL_FEATURES is exclusive with FEATURES/NO_DEFAULT_FEATURES".into(),
        ));
    }
    let mut args = Vec::new();
    if all_features {
        args.push("--all-features".into());
    }
    if no_default_features {
        args.push("--no-default-features".into());
    }
    if !features.is_empty() {
        args.push("--features".into());
        args.push(features.to_string());
    }
    Ok(args)
}

fn cargo_args(rust_root: &Path, subcmd: &str, extra: Vec<String>) -> Vec<String> {
    let mut args = vec![
        subcmd.to_string(),
        "--manifest-path".into(),
        rust_root.join("Cargo.toml").to_string_lossy().into_owned(),
        "--offline".into(),
        "--locked".into(),
    ];
    args.extend(extra);
    args
}

/// Result of running a `cargo_tools` subcommand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoHelperOutcome {
    pub exit_code: i32,
    pub stdout_lines: Vec<String>,
    pub stderr_lines: Vec<String>,
}

/// Execute `run`, `session`, `template`, `ide`, `remote`, `agent`, or `asm` via `IoClient` ports.
pub fn run_cargo_helper<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    mode: &str,
    opts: &CargoHelperOptions,
) -> Result<CargoHelperOutcome, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let package = match mode {
        "run" | "session" => "forge-local",
        "template" => "forge-template",
        "ide" => "forge-ide",
        "agent" => "forge-agent",
        "remote" => "forge-remote-https",
        "asm" if !opts.package.is_empty() => &opts.package,
        "asm" => "forge-clients",
        other => {
            return Err(RepoToolError::Config(format!(
                "unknown Cargo helper {other}"
            )))
        }
    };
    let inventory = peers(fs, proc, rust_root)?;
    let manifest = manifest_for(inventory.as_ref(), rust_root, package)?;
    let cargo_root = manifest.parent().expect("workspace manifest parent");
    match mode {
        "run" | "session" => {
            let mut argv = split_shell_words(&opts.args_raw)?;
            if mode == "session" {
                argv.push("--session".into());
            }
            let features = opts
                .features
                .split(|ch: char| ch == ',' || ch.is_whitespace())
                .filter(|f| !f.is_empty())
                .map(|f| {
                    if f == "jenkins" {
                        "terminal-jenkins"
                    } else {
                        f
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            let fargs = feature_args(opts.all_features, opts.no_default_features, &features)?;
            let mut extra = vec![
                "--package".into(),
                "forge-local".into(),
                "--bin".into(),
                "forge".into(),
            ];
            extra.extend(fargs);
            extra.push("--".into());
            extra.extend(argv);
            run_inherited(proc, cargo_args(cargo_root, "run", extra), false)
        }
        "template" => {
            let argv = split_shell_words(&opts.args_raw)?;
            let mut extra = vec![
                "--package".into(),
                "forge-template".into(),
                "--bin".into(),
                "forge-template".into(),
                "--no-default-features".into(),
                "--features".into(),
                "cli".into(),
                "--".into(),
            ];
            extra.extend(argv);
            run_inherited(proc, cargo_args(cargo_root, "run", extra), true)
        }
        "ide" => {
            let argv = split_shell_words(&opts.args_raw)?;
            let mut extra = vec![
                "--package".into(),
                "forge-ide".into(),
                "--bin".into(),
                "forge-ide".into(),
                "--no-default-features".into(),
                "--features".into(),
                "cli".into(),
                "--".into(),
            ];
            extra.extend(argv);
            run_inherited(proc, cargo_args(cargo_root, "run", extra), true)
        }
        "agent" => {
            let argv = split_shell_words(&opts.args_raw)?;
            let mut extra = vec![
                "--package".into(),
                "forge-agent".into(),
                "--bin".into(),
                "forge-agent".into(),
                "--".into(),
            ];
            extra.extend(argv);
            run_inherited(proc, cargo_args(cargo_root, "run", extra), true)
        }
        "remote" => {
            let extra = vec![
                "--package".into(),
                "forge-remote-https".into(),
                "--example".into(),
                "loopback".into(),
            ];
            run_inherited(proc, cargo_args(cargo_root, "run", extra), true)
        }
        "asm" => run_assembly(fs, proc, cargo_root, opts),
        other => Err(RepoToolError::Config(format!(
            "expected run, session, template, ide, remote, agent or asm; got {other:?}"
        ))),
    }
}

fn run_inherited<P>(
    proc: &P,
    args: Vec<String>,
    diagnostic_to_stderr: bool,
) -> Result<CargoHelperOutcome, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let diag = format!("+ cargo {}", args.join(" "));
    let mut req = RepoProcRequest::captured("cargo", args);
    req.inherit_stdio = true;
    let resp = proc.execute(req)?;
    let mut stdout_lines = Vec::new();
    let mut stderr_lines = Vec::new();
    if diagnostic_to_stderr {
        stderr_lines.push(diag);
    } else {
        stdout_lines.push(diag);
    }
    Ok(CargoHelperOutcome {
        exit_code: if resp.exit_code == 0 {
            0
        } else if resp.exit_code > 0 {
            resp.exit_code
        } else {
            1
        },
        stdout_lines,
        stderr_lines,
    })
}

fn run_assembly<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    opts: &CargoHelperOptions,
) -> Result<CargoHelperOutcome, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let package = if opts.package.is_empty() {
        "forge-clients"
    } else {
        opts.package.as_str()
    };
    let selection = if opts.asm_target.is_empty() {
        "lib"
    } else {
        opts.asm_target.as_str()
    };
    let fargs = feature_args(opts.all_features, opts.no_default_features, &opts.features)?;

    let meta_args = cargo_args(
        rust_root,
        "metadata",
        vec!["--no-deps".into(), "--format-version".into(), "1".into()],
    );
    let meta_resp = proc.execute(RepoProcRequest::captured("cargo", meta_args))?;
    if meta_resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "cargo metadata failed (exit {}): {}",
            meta_resp.exit_code,
            meta_resp.stderr_str().trim()
        )));
    }
    let metadata: Value = serde_json::from_str(&meta_resp.stdout_str())
        .map_err(|e| RepoToolError::Parse(format!("cargo metadata JSON: {e}")))?;

    let matching_pkgs: Vec<&Value> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p.get("name").and_then(Value::as_str) == Some(package))
        .collect();
    if matching_pkgs.len() != 1 {
        return Err(RepoToolError::Config(format!(
            "PACKAGE must name one workspace package, got {package:?}"
        )));
    }

    let targets_arr = matching_pkgs[0]["targets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let (matched_targets, target_args): (Vec<&Value>, Vec<String>) = if selection == "lib" {
        let matched = targets_arr
            .iter()
            .filter(|t| {
                t.get("kind")
                    .and_then(Value::as_array)
                    .is_some_and(|k| k.iter().any(|v| v.as_str() == Some("lib")))
            })
            .collect();
        (matched, vec!["--lib".into()])
    } else if let Some(bin_name) = selection.strip_prefix("bin:").filter(|s| !s.is_empty()) {
        let matched = targets_arr
            .iter()
            .filter(|t| {
                t.get("name").and_then(Value::as_str) == Some(bin_name)
                    && t.get("kind")
                        .and_then(Value::as_array)
                        .is_some_and(|k| k.iter().any(|v| v.as_str() == Some("bin")))
            })
            .collect();
        (matched, vec!["--bin".into(), bin_name.to_string()])
    } else {
        return Err(RepoToolError::Config(
            "ASM_TARGET must be lib or bin:<exact binary name>".into(),
        ));
    };

    if matched_targets.len() != 1 {
        return Err(RepoToolError::Config(format!(
            "{package} has no unique {selection:?} target"
        )));
    }
    let target_name = matched_targets[0]["name"]
        .as_str()
        .ok_or_else(|| RepoToolError::Parse("target missing name".into()))?;

    let base = rust_root.join("target").join("asm");
    let output_dir = match fs.execute(RepoFsRequest::CreateTempDir {
        parent: base,
        prefix: format!("{package}-{target_name}-"),
    })? {
        RepoFsResponse::Path(p) => p,
        _ => {
            return Err(RepoToolError::Io(
                "unexpected CreateTempDir response".into(),
            ))
        }
    };
    let output: PathBuf = output_dir.join(format!("{target_name}.s"));
    let mut codegen = vec![
        format!("--emit=asm={}", output.display()),
        "-C".into(),
        "codegen-units=1".into(),
    ];
    if opts.native {
        codegen.push("-C".into());
        codegen.push("target-cpu=native".into());
    }

    let mut extra = vec!["--release".into(), "--package".into(), package.to_string()];
    extra.extend(target_args);
    extra.extend(fargs);
    extra.push("--target-dir".into());
    extra.push(output_dir.join("build").to_string_lossy().into_owned());
    extra.push("--".into());
    extra.extend(codegen);

    let outcome = run_inherited(proc, cargo_args(rust_root, "rustc", extra), false)?;
    if outcome.exit_code != 0 {
        return Ok(outcome);
    }

    let is_file = matches!(
        fs.execute(RepoFsRequest::IsFile(output.clone()))?,
        RepoFsResponse::Bool(true)
    );
    let len = if is_file {
        match fs.execute(RepoFsRequest::FileLen(output.clone()))? {
            RepoFsResponse::Len(l) => l,
            _ => 0,
        }
    } else {
        0
    };
    if !is_file || len == 0 {
        return Err(RepoToolError::Config(
            "rustc finished but the selected assembly output is absent/empty".into(),
        ));
    }

    let mut stdout_lines = outcome.stdout_lines;
    stdout_lines.push(format!("Assembly: {}", output.display()));
    stdout_lines.push(
        "Selected target only; generic functions may be emitted only by a consuming crate.".into(),
    );
    Ok(CargoHelperOutcome {
        exit_code: 0,
        stdout_lines,
        stderr_lines: outcome.stderr_lines,
    })
}

#[cfg(test)]
#[path = "cargo_tools_test.rs"]
mod tests;
