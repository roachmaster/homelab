//! Thin CLI entrypoint for `forge-repo` (composition root over `forge-repo-tools`).

mod delivery_subcmds;
mod reap_subcmd;
mod rust_ast;
mod stage1_guards_subcmd;
mod subcmds;

use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{register_repo_tools, RepoToolsConfig};
use reap_subcmd::{run_reap_cargo_targets_subcmd, REAP_USAGE};
use rust_ast::{parse_rust_ast_args, run_rust_ast_report};
use stage1_guards_subcmd::{
    run_check_credential_parity, run_check_reachability, run_validate_comprehension,
    run_validate_requirement, CHECK_CREDENTIAL_PARITY_USAGE, CHECK_REACHABILITY_USAGE,
    VALIDATE_COMPREHENSION_USAGE, VALIDATE_REQUIREMENT_USAGE,
};
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use subcmds::run_other_subcmd;

fn default_repo_root() -> PathBuf {
    if let Some(root) = env::var_os("FORGE_REPO_ROOT") {
        return PathBuf::from(root);
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .ancestors()
        .nth(4)
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub(crate) fn env_bool(name: &str) -> Result<bool, String> {
    match env::var(name) {
        Err(_) => Ok(false),
        Ok(raw) if raw == "0" => Ok(false),
        Ok(raw) if raw == "1" => Ok(true),
        Ok(raw) => Err(format!("{name} must be 0 or 1, got {raw:?}")),
    }
}

pub(crate) enum CliError {
    Usage(String),
    Runtime(String),
}

impl From<String> for CliError {
    fn from(msg: String) -> Self {
        Self::Runtime(msg)
    }
}

impl From<&str> for CliError {
    fn from(msg: &str) -> Self {
        Self::Runtime(msg.to_string())
    }
}

pub(crate) enum RootParse {
    Help,
    Parsed {
        root: Option<PathBuf>,
        format: String,
        strict: bool,
    },
}

fn subcmd_usage(subcmd: &str) -> Option<&'static str> {
    Some(match subcmd {
        "check-cargo-locks" => "usage: forge-repo check-cargo-locks <rust-root>",
        "workspace-set" => "usage: forge-repo workspace-set <rust-root> <set> [<package>]",
        "workspace-features" => "usage: forge-repo workspace-features <rust-root> <features>",
        "workspace-manifests" => "usage: forge-repo workspace-manifests <rust-root> [<package>]",
        "check-workspaces" => "usage: forge-repo check-workspaces <rust-root>",
        "rust-ast" => "usage: forge-repo rust-ast [--root <PATH> | <PATH>] [--format json|text] [--min-lines <N>] [--max-lines <N>] [--spans] [--all-files]",
        "check-imports" => {
            "usage: forge-repo check-imports [--root <PATH> | <PATH>] [--strict] [--format json|text]"
        }
        "check-core-layers" => "usage: forge-repo check-core-layers [--root <PATH> | <PATH>]",
        "check-deps" => "usage: forge-repo check-deps [--root <PATH> | <PATH>]",
        "boot-check" => "usage: forge-repo boot-check [--root <PATH> | <PATH>]",
        "check-process-exec" => "usage: forge-repo check-process-exec [--root <PATH> | <PATH>]",
        "check-reachability" => CHECK_REACHABILITY_USAGE,
        "check-credential-parity" => CHECK_CREDENTIAL_PARITY_USAGE,
        "validate-requirement" => VALIDATE_REQUIREMENT_USAGE,
        "validate-comprehension" => VALIDATE_COMPREHENSION_USAGE,
        "audit-postgres-connections" => {
            "usage: forge-repo audit-postgres-connections [--root <PATH> | <PATH>] [--format json|text]"
        }
        "check-test-summary" => {
            "usage: forge-repo check-test-summary [--file <PATH>] [--min-passed <N>] [--max-ignored <M>]"
        }
        "fmt" => "usage: forge-repo fmt",
        "fmt-check" => "usage: forge-repo fmt-check",
        "portal-style-check" => "usage: forge-repo portal-style-check",
        "ast-yaml" => "usage: forge-repo ast-yaml [--out <PATH>]",
        "affected" => "usage: forge-repo affected <build|check|test|check-portal-ui> [--changed-file <PATH> ...]",
        "affected-plan-check" => "usage: forge-repo affected-plan-check <plan.yaml> <mode>",
        "dead-code" => "usage: forge-repo dead-code",
        "cargo" => "usage: forge-repo cargo <run|session|template|ide|remote|agent|asm>",
        "ui" => "usage: forge-repo ui <build|check|serve>",
        "game-cook" => "usage: forge-repo game-cook [--out <PATH>] [--archive <PATH>]",
        "release-assets" => "usage: forge-repo release-assets [--prebuilt]",
        "ui-qa" => "usage: forge-repo ui-qa",
        "pin-check" => "usage: forge-repo pin-check --task-base <sha> (--main-tip <sha> | --main-ref <ref>) --workflow-digest <sha256> --recipe-digest <sha256> [--generation <n>] [--format json|text]",
        "conflict-scan" => "usage: forge-repo conflict-scan --base <ref> --candidate <ref> [--task-id <id>] [--task-owned <path>]... [--generated-rule <pattern>=<cmd>]... [--human-author <name>]... [--format json|text]",
        "pin-refresh" => "usage: forge-repo pin-refresh --task-base <sha> (--main-tip <sha> | --main-ref <ref>) --candidate <ref> --workflow-digest <sha256> --recipe-digest <sha256> --actor-id <id> [--actor-kind <kind>] [--generation <n>] [--gate <name>=<cmd>]... [--format json|text]",
        "merge-orchestrate" => "usage: forge-repo merge-orchestrate --base <ref> --candidate <ref> [--ci-signal reconciliation-needed|passed|failed] [--task-id <id>] [--task-owned <path>]... [--generated-rule <pattern>=<cmd>]... [--human-author <name>]... [--format json|text]",
        "pre-ci-gate" => "usage: forge-repo pre-ci-gate [--base <ref>] [--candidate <ref>] [--max-files <n>] [--max-lines <n>] [--checklist <json>] [--run-tests] [--format json|text]",
        "release-procedure" => "usage: forge-repo release-procedure --checkpoint <path> [--out <path>] [--dry-run | --execute] [--format json|text]",
        "record-takeover" => "usage: forge-repo record-takeover --checkpoint <path> --request <path.json> [--format json|text]",
        "reap-cargo-targets" => REAP_USAGE,
        _ => return None,
    })
}

pub(crate) fn parse_root_args(
    rest: &[String],
    usage_str: &str,
    allow_format: bool,
    allow_strict: bool,
) -> Result<RootParse, CliError> {
    let mut format = "text".to_string();
    let mut strict = false;
    let mut flag_root: Option<PathBuf> = None;
    let mut pos_root: Option<PathBuf> = None;
    let mut i = 0;

    while i < rest.len() {
        match rest[i].as_str() {
            "-h" | "--help" => return Ok(RootParse::Help),
            "--strict" if allow_strict => {
                strict = true;
                i += 1;
            }
            "--format" if allow_format => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(CliError::Usage(format!(
                        "--format requires a value\n{usage_str}"
                    )));
                };
                if !matches!(val.as_str(), "json" | "text") {
                    return Err(CliError::Usage(format!(
                        "--format must be json or text, got {val:?}\n{usage_str}"
                    )));
                }
                format = val.clone();
                i += 2;
            }
            "--root" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(CliError::Usage(format!(
                        "--root requires a path\n{usage_str}"
                    )));
                };
                if val.starts_with('-') {
                    return Err(CliError::Usage(format!(
                        "--root expects a path, got flag {val:?}\n{usage_str}"
                    )));
                }
                if flag_root.is_some() {
                    return Err(CliError::Usage(format!(
                        "--root specified more than once\n{usage_str}"
                    )));
                }
                flag_root = Some(PathBuf::from(val));
                i += 2;
            }
            arg if arg.starts_with('-') => {
                return Err(CliError::Usage(format!(
                    "unexpected flag {arg:?}\n{usage_str}"
                )));
            }
            arg => {
                if pos_root.is_some() {
                    return Err(CliError::Usage(format!(
                        "unexpected extra positional argument {arg:?}\n{usage_str}"
                    )));
                }
                pos_root = Some(PathBuf::from(arg));
                i += 1;
            }
        }
    }

    let root = match (flag_root, pos_root) {
        (Some(_), Some(_)) => {
            return Err(CliError::Usage(format!(
                "pass either --root <PATH> or a positional <PATH>, not both\n{usage_str}"
            )));
        }
        (Some(p), None) | (None, Some(p)) => Some(p),
        (None, None) => None,
    };

    Ok(RootParse::Parsed {
        root,
        format,
        strict,
    })
}

fn run() -> Result<i32, CliError> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(subcmd) = args.first().map(String::as_str) else {
        return Err(CliError::Usage(usage()));
    };
    if matches!(subcmd, "-h" | "--help") {
        println!("{}", usage());
        return Ok(0);
    }
    let rest = &args[1..];
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        if let Some(u) = subcmd_usage(subcmd) {
            println!("{u}");
            return Ok(0);
        }
        return Err(CliError::Usage(format!(
            "unknown subcommand `{subcmd}`\n{}",
            usage()
        )));
    }

    let repo_root = if subcmd == "affected" && rest.iter().any(|a| a == "--main") {
        let cwd = env::current_dir().map_err(|e| e.to_string())?;
        // A released binary can run on any agent PVC. The first-parent diff belongs to its checkout.
        let checkout = cwd
            .ancestors()
            .find(|p| p.join(".git").exists())
            .ok_or_else(|| "main selection requires a Git checkout".to_string())?;
        if !checkout.join("src/rust/Cargo.toml").is_file()
            && !checkout.join("src/rust/workspaces.yaml").is_file()
        {
            return Err(CliError::Runtime(
                "main checkout has no Forge Rust workspace".into(),
            ));
        }
        checkout.to_owned()
    } else {
        default_repo_root()
    };
    let config = RepoToolsConfig::for_repo_root(&repo_root);
    let group = register_repo_tools(config).map_err(|e| e.to_string())?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?;
    let ((), factories) = frozen.into_factories();
    let provider = factories
        .service
        .into_singleton()
        .map_err(|e| e.to_string())?;
    let svc = provider.acquire().map_err(|e| e.to_string())?;

    match subcmd {
        "workspace-set" => {
            if !(2..=3).contains(&rest.len()) {
                return Err(CliError::Usage(subcmd_usage(subcmd).unwrap().into()));
            }
            let root = std::fs::canonicalize(&rest[0]).map_err(|e| format!("{}: {e}", rest[0]))?;
            let manifest = svc
                .workspace_set(&root, &rest[1], rest.get(2).map(String::as_str))
                .map_err(|e| e.to_string())?;
            println!("{}", manifest.display());
            Ok(0)
        }
        "check-cargo-locks" => {
            let [root] = rest else {
                return Err(CliError::Usage(subcmd_usage(subcmd).unwrap().into()));
            };
            let root = std::fs::canonicalize(root).map_err(|e| format!("{root}: {e}"))?;
            let count = svc.check_cargo_locks(&root).map_err(|e| e.to_string())?;
            println!("{count} distinct package identities across the ten shipping locks");
            Ok(0)
        }
        "workspace-features" => {
            let [root, features] = rest else {
                return Err(CliError::Usage(subcmd_usage(subcmd).unwrap().into()));
            };
            let root = std::fs::canonicalize(root).map_err(|e| format!("{root}: {e}"))?;
            let rows = svc
                .workspace_features(&root, features)
                .map_err(|e| e.to_string())?;
            for (manifest, features) in rows {
                println!("{}\t{}", manifest.display(), features);
            }
            Ok(0)
        }
        "workspace-manifests" | "check-workspaces" => {
            if rest.is_empty() || rest.len() > if subcmd == "check-workspaces" { 1 } else { 2 } {
                return Err(CliError::Usage(subcmd_usage(subcmd).unwrap().into()));
            }
            let root = std::fs::canonicalize(&rest[0]).map_err(|e| format!("{}: {e}", rest[0]))?;
            if subcmd == "check-workspaces" {
                let count = svc.check_workspaces(&root).map_err(|e| e.to_string())?;
                println!("{count} shipping packages checked");
            } else {
                for manifest in svc
                    .workspace_manifests(&root, rest.get(1).map(String::as_str))
                    .map_err(|e| e.to_string())?
                {
                    println!("{}", manifest.display());
                }
            }
            Ok(0)
        }
        "rust-ast" => {
            let u = subcmd_usage("rust-ast").unwrap();
            let opts = match parse_rust_ast_args(rest, u)? {
                Some(opts) => opts,
                None => {
                    println!("{u}");
                    return Ok(0);
                }
            };
            let graph = svc
                .build_rust_ast(opts.root.as_deref())
                .map_err(|e| e.to_string())?;
            run_rust_ast_report(&graph, &opts)
        }
        "check-imports" => {
            let u = subcmd_usage("check-imports").unwrap();
            let (root, format, strict) = match parse_root_args(rest, u, true, true)? {
                RootParse::Help => {
                    println!("{u}");
                    return Ok(0);
                }
                RootParse::Parsed {
                    root,
                    format,
                    strict,
                } => (root, format, strict),
            };
            let findings = svc
                .check_imports(root.as_deref())
                .map_err(|e| e.to_string())?;
            let errors = findings.iter().filter(|f| f.level == "error").count();
            let warns = findings.iter().filter(|f| f.level == "warn").count();
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&findings).map_err(|e| e.to_string())?
                );
            } else {
                for f in &findings {
                    println!(
                        "{}:{}: {} [{}] {}",
                        f.file, f.line, f.level, f.rule, f.message
                    );
                }
                println!("{errors} error(s), {warns} warning(s)");
            }
            Ok(if errors > 0 || (strict && warns > 0) {
                1
            } else {
                0
            })
        }
        "check-core-layers" => {
            let u = subcmd_usage("check-core-layers").unwrap();
            let root = match parse_root_args(rest, u, false, false)? {
                RootParse::Help => {
                    println!("{u}");
                    return Ok(0);
                }
                RootParse::Parsed { root, .. } => root,
            };
            let target = root.as_deref().unwrap_or_else(|| svc.rust_root());
            let crate_dir = if target.file_name().and_then(|n| n.to_str()) == Some("forge-core") {
                target.to_path_buf()
            } else {
                target.join("kernel/forge-core")
            };
            let findings = svc
                .check_core_layers(Some(&crate_dir))
                .map_err(|e| e.to_string())?;
            for f in &findings {
                println!(
                    "{}:{}: error: {}",
                    crate_dir.join(&f.file).display(),
                    f.line,
                    f.message
                );
            }
            println!("Core layer check: {} error(s)", findings.len());
            Ok(if findings.is_empty() { 0 } else { 1 })
        }
        "check-deps" => {
            let u = subcmd_usage("check-deps").unwrap();
            let root = match parse_root_args(rest, u, false, false)? {
                RootParse::Help => {
                    println!("{u}");
                    return Ok(0);
                }
                RootParse::Parsed { root, .. } => root,
            };
            let report = svc
                .check_dependencies(root.as_deref())
                .map_err(|e| e.to_string())?;
            for msg in &report.messages {
                println!("{msg}");
            }
            Ok(0)
        }
        "boot-check" => {
            let u = subcmd_usage("boot-check").unwrap();
            let root = match parse_root_args(rest, u, false, false)? {
                RootParse::Help => {
                    println!("{u}");
                    return Ok(0);
                }
                RootParse::Parsed { root, .. } => root,
            };
            let suites = svc.check_boot(root.as_deref()).map_err(|e| e.to_string())?;
            let mut passed = 0;
            for suite in &suites {
                println!(
                    "{} / {}  {} passed",
                    suite.package, suite.target, suite.passed
                );
                passed += suite.passed;
            }
            println!(
                "Forge boot check passed {} suites and {passed} tests",
                suites.len()
            );
            Ok(0)
        }
        "audit-postgres-connections" => {
            let u = subcmd_usage("audit-postgres-connections").unwrap();
            let (root, format) = match parse_root_args(rest, u, true, false)? {
                RootParse::Help => {
                    println!("{u}");
                    return Ok(0);
                }
                RootParse::Parsed { root, format, .. } => (root, format),
            };
            let target = root.as_deref().unwrap_or_else(|| svc.rust_root());
            let sites = svc
                .audit_postgres_connections(Some(target))
                .map_err(|e| e.to_string())?;
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&sites).map_err(|e| e.to_string())?
                );
            } else {
                for site in &sites {
                    println!(
                        "{}:{}: raw PostgreSQL connection",
                        target.join(&site.file).display(),
                        site.line
                    );
                }
                println!("PostgreSQL connection audit: {} site(s)", sites.len());
            }
            Ok(0)
        }
        "check-process-exec" => {
            let u = subcmd_usage("check-process-exec").unwrap();
            let root = match parse_root_args(rest, u, false, false)? {
                RootParse::Help => {
                    println!("{u}");
                    return Ok(0);
                }
                RootParse::Parsed { root, .. } => root,
            };
            let report = svc
                .check_process_exec(root.as_deref())
                .map_err(|e| e.to_string())?;
            if !report.errors.is_empty() {
                for err in &report.errors {
                    eprintln!("ERROR: {err}");
                }
                return Ok(1);
            }
            println!(
                "Process-exec guard: 0 error(s) ({} files scanned, {} allowlisted sites across {} files)",
                report.files_scanned,
                report.total_sites(),
                report.seen.len()
            );
            Ok(0)
        }
        "check-reachability" => run_check_reachability(svc, rest),
        "check-credential-parity" => run_check_credential_parity(svc, rest),
        "validate-requirement" => run_validate_requirement(svc, rest),
        "validate-comprehension" => run_validate_comprehension(svc, rest),
        "reap-cargo-targets" => run_reap_cargo_targets_subcmd(svc, rest),
        other => run_other_subcmd(svc, other, rest).map_err(CliError::Runtime),
    }
}

pub(crate) fn usage() -> String {
    "usage: forge-repo <workspace-manifests|workspace-set|workspace-features|check-cargo-locks|check-workspaces|rust-ast|check-imports|check-core-layers|check-deps|boot-check|check-process-exec|check-reachability|check-credential-parity|validate-requirement|validate-comprehension|audit-postgres-connections|check-test-summary|fmt|fmt-check|portal-style-check|ast-yaml|affected|affected-plan-check|dead-code|cargo|ui|game-cook|release-assets|ui-qa|pin-check|conflict-scan|pin-refresh|merge-orchestrate|pre-ci-gate|release-procedure|record-takeover|reap-cargo-targets> [args]".into()
}

fn main() -> ExitCode {
    match run() {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => ExitCode::from(code.clamp(1, 255) as u8),
        Err(CliError::Usage(err)) => {
            eprintln!("forge-repo: {err}");
            ExitCode::from(2)
        }
        Err(CliError::Runtime(err)) => {
            eprintln!("forge-repo: {err}");
            ExitCode::FAILURE
        }
    }
}
