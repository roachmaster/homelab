//! Thin CLI entrypoint for `forge-repo` (composition root over `forge-repo-tools`).

use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{
    register_repo_tools, split_shell_words, AffectedOptions, CargoHelperOptions,
    CiReconciliationSignal, ConflictScanInput, DeadCodeOptions, FmtOptions, GateSpec,
    GeneratorRule, MainTipSource, MergeOrchestrateInput, PinCheckInput, PinContext,
    PinRefreshActor, PinRefreshInput, RepoToolsConfig, SystemQaDriver,
};
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

fn default_repo_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn env_bool(name: &str) -> Result<bool, String> {
    match env::var(name) {
        Err(_) => Ok(false),
        Ok(raw) if raw == "0" => Ok(false),
        Ok(raw) if raw == "1" => Ok(true),
        Ok(raw) => Err(format!("{name} must be 0 or 1, got {raw:?}")),
    }
}

enum CliError {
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

enum RootParse {
    Help,
    Parsed {
        root: Option<PathBuf>,
        format: String,
        strict: bool,
    },
}

fn subcmd_usage(subcmd: &str) -> Option<&'static str> {
    Some(match subcmd {
        "rust-ast" => "usage: forge-repo rust-ast [--root <PATH> | <PATH>] [--format json|text] [--min-lines <N>] [--max-lines <N>] [--spans] [--all-files]",
        "check-imports" => {
            "usage: forge-repo check-imports [--root <PATH> | <PATH>] [--strict] [--format json|text]"
        }
        "check-core-layers" => "usage: forge-repo check-core-layers [--root <PATH> | <PATH>]",
        "check-deps" => "usage: forge-repo check-deps [--root <PATH> | <PATH>]",
        "check-process-exec" => "usage: forge-repo check-process-exec [--root <PATH> | <PATH>]",
        "fmt" => "usage: forge-repo fmt",
        "fmt-check" => "usage: forge-repo fmt-check",
        "portal-style-check" => "usage: forge-repo portal-style-check",
        "ast-yaml" => "usage: forge-repo ast-yaml [--out <PATH>]",
        "affected" => "usage: forge-repo affected <build|check|test|check-portal-ui> [--changed-file <PATH> ...]",
        "affected-plan-check" => "usage: forge-repo affected-plan-check <plan.yaml> <mode>",
        "dead-code" => "usage: forge-repo dead-code",
        "cargo" => "usage: forge-repo cargo <run|session|template|ide|remote|agent|asm>",
        "ui" => "usage: forge-repo ui <build|check|serve>",
        "ui-qa" => "usage: forge-repo ui-qa",
        "pin-check" => "usage: forge-repo pin-check --task-base <sha> (--main-tip <sha> | --main-ref <ref>) --workflow-digest <sha256> --recipe-digest <sha256> [--generation <n>] [--format json|text]",
        "conflict-scan" => "usage: forge-repo conflict-scan --base <ref> --candidate <ref> [--task-id <id>] [--task-owned <path>]... [--generated-rule <pattern>=<cmd>]... [--human-author <name>]... [--format json|text]",
        "pin-refresh" => "usage: forge-repo pin-refresh --task-base <sha> (--main-tip <sha> | --main-ref <ref>) --candidate <ref> --workflow-digest <sha256> --recipe-digest <sha256> --actor-id <id> [--actor-kind <kind>] [--generation <n>] [--gate <name>=<cmd>]... [--format json|text]",
        "merge-orchestrate" => "usage: forge-repo merge-orchestrate --base <ref> --candidate <ref> [--ci-signal reconciliation-needed|passed|failed] [--task-id <id>] [--task-owned <path>]... [--generated-rule <pattern>=<cmd>]... [--human-author <name>]... [--format json|text]",
        _ => return None,
    })
}

fn parse_root_args(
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

    let repo_root = default_repo_root();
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
                target.join("forge-core")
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
        other => run_other_subcmd(svc, other, rest).map_err(CliError::Runtime),
    }
}

fn run_other_subcmd(
    svc: &forge_repo_tools::RepoToolsService<
        forge_repo_tools::SystemRepoFs,
        forge_repo_tools::SystemRepoProcess,
    >,
    subcmd: &str,
    rest: &[String],
) -> Result<i32, String> {
    match subcmd {
        "fmt" | "fmt-check" => {
            let package = env::var("PACKAGE").unwrap_or_default().trim().to_string();
            let changed_only = env_bool("CHANGED_ONLY")?;
            let base_ref = {
                let v = env::var("BASE_REF").unwrap_or_default();
                let t = v.trim();
                if t.is_empty() {
                    "HEAD".to_string()
                } else {
                    t.to_string()
                }
            };
            let msg = svc
                .run_fmt(&FmtOptions {
                    check: subcmd == "fmt-check",
                    package,
                    changed_only,
                    base_ref,
                })
                .map_err(|e| e.to_string())?;
            println!("{msg}");
            Ok(0)
        }
        "portal-style-check" => {
            let report = svc.run_portal_style_check().map_err(|e| e.to_string())?;
            if !report.errors.is_empty() {
                for err in &report.errors {
                    eprintln!("FAIL: {err}");
                }
                return Ok(1);
            }
            println!(
                "PASS: portal style check (Rust rustfmt, {} YAML declarations parsed via serde_yaml_ng)",
                report.yaml_checked
            );
            Ok(0)
        }
        "ast-yaml" => {
            let mut out_path = env::var("AST_OUT")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            if rest.len() == 2 && rest[0] == "--out" {
                out_path = Some(PathBuf::from(&rest[1]));
            } else if !rest.is_empty() {
                return Err("usage: forge-repo ast-yaml [--out PATH]".into());
            }
            let (written, digest) = svc
                .write_ast_graph(out_path.as_deref())
                .map_err(|e| e.to_string())?;
            println!("AST_GRAPH {} sha256={digest}", written.display());
            Ok(0)
        }
        "affected" => {
            let Some(mode) = rest.first().map(String::as_str) else {
                return Err(
                    "usage: forge-repo affected <build|check|test|check-portal-ui> [--changed-file PATH ...]"
                        .into(),
                );
            };
            let mut explicit_files = Vec::new();
            let mut i = 1;
            while i < rest.len() {
                if rest[i] == "--changed-file" && i + 1 < rest.len() {
                    explicit_files.push(rest[i + 1].clone());
                    i += 2;
                } else {
                    return Err(format!("affected: unexpected argument {:?}", rest[i]));
                }
            }
            let opts = AffectedOptions {
                mode: mode.to_string(),
                scope: env_str("SCOPE", "all"),
                base_ref: env_str("BASE_REF", "HEAD"),
                include_dev: env_bool("INCLUDE_DEV")?,
                dry_run: env_bool("DRY_RUN")?,
                allow_global: env_bool("ALLOW_GLOBAL")?,
                refresh_ast: env_bool_default("REFRESH_AST", true)?,
                ast_out: env_opt_path("AST_OUT"),
                ast_baseline: env_opt_path("AST_BASELINE"),
                plan_out: env_opt_path("AFFECTED_PLAN_OUT"),
                explicit_files,
            };
            let outcome = svc.run_affected(&opts).map_err(|e| e.to_string())?;
            for line in outcome.stdout_lines {
                println!("{line}");
            }
            for line in outcome.stderr_lines {
                eprintln!("{line}");
            }
            Ok(outcome.exit_code)
        }
        "affected-plan-check" => {
            if rest.len() != 2 {
                return Err("usage: forge-repo affected-plan-check <plan.yaml> <mode>".into());
            }
            let (code, msg) = svc
                .check_affected_plan_deferral(&PathBuf::from(&rest[0]), &rest[1])
                .map_err(|e| e.to_string())?;
            if code == 0 {
                println!("{msg}");
            } else {
                eprintln!("{msg}");
            }
            Ok(code)
        }
        "dead-code" => {
            let opts = DeadCodeOptions {
                scope: env_str("SCOPE", "all"),
                changed_only: env_bool("CHANGED_ONLY")?,
                base_ref: env_str("BASE_REF", "HEAD"),
                refresh_ast: env_bool_default("REFRESH_AST", true)?,
                ast_out: env_opt_path("AST_OUT"),
                report_out: env_opt_path("DEAD_CODE_OUT"),
            };
            let outcome = svc.run_dead_code(&opts).map_err(|e| e.to_string())?;
            if let Some(orphans) =
                outcome.report["layer2_rust_yaml_ast"]["advisory_orphan_candidates"].as_array()
            {
                for item in orphans {
                    eprintln!(
                        "ADVISORY orphan .rs candidate (unproven): {} (crate {})",
                        item["file"].as_str().unwrap_or(""),
                        item["crate"].as_str().unwrap_or("")
                    );
                }
            }
            println!("{}", outcome.summary_line);
            Ok(if outcome.passed { 0 } else { 1 })
        }
        "cargo" => {
            if rest.len() != 1 {
                return Err(
                    "usage: forge-repo cargo <run|session|template|ide|remote|agent|asm>".into(),
                );
            }
            let opts = CargoHelperOptions {
                args_raw: env::var("ARGS").unwrap_or_else(|_| "--help".into()),
                package: env::var("PACKAGE").unwrap_or_default().trim().to_string(),
                asm_target: env_str("ASM_TARGET", "lib"),
                features: env::var("FEATURES").unwrap_or_default().trim().to_string(),
                all_features: env_bool("ALL_FEATURES")?,
                no_default_features: env_bool("NO_DEFAULT_FEATURES")?,
                native: env_bool("NATIVE")?,
            };
            let outcome = svc
                .run_cargo_helper(&rest[0], &opts)
                .map_err(|e| e.to_string())?;
            for line in outcome.stdout_lines {
                println!("{line}");
            }
            for line in outcome.stderr_lines {
                eprintln!("{line}");
            }
            Ok(outcome.exit_code)
        }
        "ui" => {
            if rest.len() != 1 {
                return Err("usage: forge-repo ui <build|check|serve>".into());
            }
            match rest[0].as_str() {
                "serve" => {
                    let args_raw = env::var("ARGS").unwrap_or_else(|_| "--help".into());
                    svc.serve_ui(&args_raw).map_err(|e| e.to_string())
                }
                "build" => {
                    let archive = env::var("FORGE_COOKED_REPLAY_ARCHIVE").ok();
                    let (assets, _) = svc
                        .build_ui_assets(archive.as_deref())
                        .map_err(|e| e.to_string())?;
                    println!("ASSETS {}", assets.display());
                    Ok(0)
                }
                "check" => {
                    let assets = svc.check_ui_assets().map_err(|e| e.to_string())?;
                    println!("PASS: deterministic generated assets, JavaScript grammar, real WASM ABI, isolated worker faults and input-presentation checks");
                    println!("ASSETS {}", assets.display());
                    Ok(0)
                }
                other => Err(format!("ui: expected build, check or serve; got {other:?}")),
            }
        }
        "ui-qa" => {
            if !rest.is_empty() {
                eprintln!("ui-qa: no arguments; use QA_OUTPUT_ROOT to choose an output parent");
                return Ok(2);
            }
            let parent = env_opt_path("QA_OUTPUT_ROOT")
                .unwrap_or_else(|| svc.rust_root().join("target/ui-qa"));
            let output = match svc.reserve_qa_output_dir(&parent) {
                Ok(p) => p,
                Err(_) => {
                    eprintln!(
                        "ui-qa: cannot reserve a new output directory; no existing report changed"
                    );
                    return Ok(2);
                }
            };
            println!("QA_OUTPUT {}", output.display());
            let outcome = svc
                .run_ui_qa(&SystemQaDriver, &output)
                .map_err(|e| e.to_string())?;
            if outcome.exit_code == 0 {
                println!("{}", outcome.message);
            } else {
                eprintln!("{}", outcome.message);
            }
            Ok(outcome.exit_code)
        }
        "pin-check" => {
            let mut task_base: Option<String> = None;
            let mut main_tip: Option<String> = None;
            let mut main_ref: Option<String> = None;
            let mut workflow_digest: Option<String> = None;
            let mut recipe_digest: Option<String> = None;
            let mut generation: u32 = 0;
            let mut format = "text".to_string();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--task-base" if i + 1 < rest.len() => {
                        task_base = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--main-tip" if i + 1 < rest.len() => {
                        main_tip = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--main-ref" if i + 1 < rest.len() => {
                        main_ref = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--workflow-digest" if i + 1 < rest.len() => {
                        workflow_digest = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--recipe-digest" if i + 1 < rest.len() => {
                        recipe_digest = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--generation" if i + 1 < rest.len() => {
                        generation = rest[i + 1].parse::<u32>().map_err(|_| {
                            format!("pin-check: invalid --generation {:?}", rest[i + 1])
                        })?;
                        i += 2;
                    }
                    "--format" if i + 1 < rest.len() => {
                        format = rest[i + 1].clone();
                        i += 2;
                    }
                    other => {
                        return Err(format!(
                            "pin-check: unexpected argument {other:?}\nusage: forge-repo pin-check --task-base <sha> (--main-tip <sha> | --main-ref <ref>) --workflow-digest <sha256> --recipe-digest <sha256> [--generation <n>] [--format json|text]"
                        ));
                    }
                }
            }
            if !matches!(format.as_str(), "json" | "text") {
                return Err(format!(
                    "pin-check: --format must be json or text, got {format:?}"
                ));
            }
            let task_base = task_base.ok_or("pin-check: --task-base is required")?;
            let workflow_digest =
                workflow_digest.ok_or("pin-check: --workflow-digest is required")?;
            let recipe_digest = recipe_digest.ok_or("pin-check: --recipe-digest is required")?;
            let input = match (main_tip, main_ref) {
                (Some(tip), None) => {
                    let ctx =
                        PinContext::new(task_base, tip, workflow_digest, recipe_digest, generation)
                            .map_err(|e| e.to_string())?;
                    PinCheckInput::from_context(ctx).map_err(|e| e.to_string())?
                }
                (None, Some(reference)) => PinCheckInput::with_main_ref(
                    task_base,
                    reference,
                    workflow_digest,
                    recipe_digest,
                    generation,
                )
                .map_err(|e| e.to_string())?,
                (Some(_), Some(_)) => {
                    return Err("pin-check: pass either --main-tip or --main-ref, not both".into());
                }
                (None, None) => {
                    return Err("pin-check: one of --main-tip or --main-ref is required".into());
                }
            };
            let report = svc.pin_check(&input).map_err(|e| e.to_string())?;
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!("verdict={}", report.verdict.as_str());
                if let Some(drift) = &report.base_revision {
                    println!("base_revision: {} -> {}", drift.old, drift.new);
                }
                if let Some(drift) = &report.policy_digest {
                    println!("policy_digest: {} -> {}", drift.old, drift.new);
                }
            }
            Ok(0)
        }
        "conflict-scan" => {
            let mut base: Option<String> = None;
            let mut candidate: Option<String> = None;
            let mut task_id: Option<String> = None;
            let mut task_owned_paths: Vec<String> = Vec::new();
            let mut generated_rules: Vec<GeneratorRule> = Vec::new();
            let mut human_authors: Vec<String> = Vec::new();
            let mut format = "text".to_string();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--base" if i + 1 < rest.len() => {
                        base = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--candidate" if i + 1 < rest.len() => {
                        candidate = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--task-id" if i + 1 < rest.len() => {
                        task_id = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--task-owned" if i + 1 < rest.len() => {
                        task_owned_paths.push(rest[i + 1].clone());
                        i += 2;
                    }
                    "--generated-rule" if i + 1 < rest.len() => {
                        let raw = &rest[i + 1];
                        let Some((pattern, command)) = raw.split_once('=') else {
                            return Err(format!(
                                "conflict-scan: --generated-rule expects <pattern>=<command>, got {raw:?}"
                            ));
                        };
                        generated_rules.push(GeneratorRule::new(pattern, command));
                        i += 2;
                    }
                    "--human-author" if i + 1 < rest.len() => {
                        human_authors.push(rest[i + 1].clone());
                        i += 2;
                    }
                    "--format" if i + 1 < rest.len() => {
                        format = rest[i + 1].clone();
                        i += 2;
                    }
                    other => {
                        return Err(format!(
                            "conflict-scan: unexpected argument {other:?}\nusage: forge-repo conflict-scan --base <ref> --candidate <ref> [--task-id <id>] [--task-owned <path>]... [--generated-rule <pattern>=<cmd>]... [--human-author <name>]... [--format json|text]"
                        ));
                    }
                }
            }
            if !matches!(format.as_str(), "json" | "text") {
                return Err(format!(
                    "conflict-scan: --format must be json or text, got {format:?}"
                ));
            }
            let base = base.ok_or("conflict-scan: --base is required")?;
            let candidate = candidate.ok_or("conflict-scan: --candidate is required")?;
            let mut input = ConflictScanInput::new(base, candidate).map_err(|e| e.to_string())?;
            input.task_id = task_id;
            input.task_owned_paths = task_owned_paths;
            input.generated_rules = generated_rules;
            input.human_authors = human_authors;
            input.validate().map_err(|e| e.to_string())?;

            let ctx = svc.conflict_scan(&input).map_err(|e| e.to_string())?;
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ctx).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "verdict={:?} conflicts={}",
                    ctx.verdict,
                    ctx.conflicts.len()
                );
                for c in &ctx.conflicts {
                    println!(
                        "{}: {} [{}] ({})",
                        c.path,
                        c.class.as_str(),
                        c.action.as_str(),
                        c.evidence.reason
                    );
                }
            }
            Ok(0)
        }
        "pin-refresh" => {
            let mut task_base: Option<String> = None;
            let mut main_tip: Option<String> = None;
            let mut main_ref: Option<String> = None;
            let mut candidate: Option<String> = None;
            let mut workflow_digest: Option<String> = None;
            let mut recipe_digest: Option<String> = None;
            let mut generation: u32 = 0;
            let mut actor_kind = "operator".to_string();
            let mut actor_id: Option<String> = None;
            let mut gates: Vec<GateSpec> = Vec::new();
            let mut format = "text".to_string();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--task-base" if i + 1 < rest.len() => {
                        task_base = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--main-tip" if i + 1 < rest.len() => {
                        main_tip = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--main-ref" if i + 1 < rest.len() => {
                        main_ref = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--candidate" if i + 1 < rest.len() => {
                        candidate = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--workflow-digest" if i + 1 < rest.len() => {
                        workflow_digest = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--recipe-digest" if i + 1 < rest.len() => {
                        recipe_digest = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--generation" if i + 1 < rest.len() => {
                        generation = rest[i + 1].parse::<u32>().map_err(|_| {
                            format!("pin-refresh: invalid --generation {:?}", rest[i + 1])
                        })?;
                        i += 2;
                    }
                    "--actor-kind" if i + 1 < rest.len() => {
                        actor_kind = rest[i + 1].clone();
                        i += 2;
                    }
                    "--actor-id" if i + 1 < rest.len() => {
                        actor_id = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--gate" if i + 1 < rest.len() => {
                        let raw = &rest[i + 1];
                        let Some((name, cmd)) = raw.split_once('=') else {
                            return Err(format!(
                                "pin-refresh: --gate expects <name>=<command>, got {raw:?}"
                            ));
                        };
                        let words = split_shell_words(cmd).map_err(|e| e.to_string())?;
                        let Some((program, cmd_args)) = words.split_first() else {
                            return Err(format!("pin-refresh: empty command for --gate {name:?}"));
                        };
                        gates.push(GateSpec::new(name, program, cmd_args.to_vec()));
                        i += 2;
                    }
                    "--format" if i + 1 < rest.len() => {
                        format = rest[i + 1].clone();
                        i += 2;
                    }
                    other => {
                        return Err(format!(
                            "pin-refresh: unexpected argument {other:?}\nusage: forge-repo pin-refresh --task-base <sha> (--main-tip <sha> | --main-ref <ref>) --candidate <ref> --workflow-digest <sha256> --recipe-digest <sha256> --actor-id <id> [--actor-kind <kind>] [--generation <n>] [--gate <name>=<cmd>]... [--format json|text]"
                        ));
                    }
                }
            }
            if !matches!(format.as_str(), "json" | "text") {
                return Err(format!(
                    "pin-refresh: --format must be json or text, got {format:?}"
                ));
            }
            let task_base = task_base.ok_or("pin-refresh: --task-base is required")?;
            let candidate = candidate.ok_or("pin-refresh: --candidate is required")?;
            let workflow_digest =
                workflow_digest.ok_or("pin-refresh: --workflow-digest is required")?;
            let recipe_digest = recipe_digest.ok_or("pin-refresh: --recipe-digest is required")?;
            let actor_id = actor_id.ok_or("pin-refresh: --actor-id is required")?;
            let main_tip_source = match (main_tip, main_ref) {
                (Some(sha), None) => MainTipSource::Explicit { sha },
                (None, Some(reference)) => MainTipSource::GitRef { reference },
                (Some(_), Some(_)) => {
                    return Err(
                        "pin-refresh: pass either --main-tip or --main-ref, not both".into(),
                    );
                }
                (None, None) => {
                    return Err("pin-refresh: one of --main-tip or --main-ref is required".into());
                }
            };
            let input = PinRefreshInput {
                task_base_revision: task_base,
                main_tip: main_tip_source,
                candidate,
                workflow_policy_digest: workflow_digest,
                recipe_policy_digest: recipe_digest,
                generation_count: generation,
                actor: PinRefreshActor::new(actor_kind, actor_id),
                gates,
            };
            let report = svc.pin_refresh(&input).map_err(|e| e.to_string())?;
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else if let Some(refusal) = report.refusal {
                println!(
                    "status=refused refusal={} detail={}",
                    refusal.as_str(),
                    report.detail.as_deref().unwrap_or("")
                );
            } else if let Some(audit) = &report.audit_record {
                println!(
                    "status=refreshed base={}->{} candidate={} gates={}",
                    audit.old_base,
                    audit.new_base,
                    audit.candidate.new_commit,
                    audit.gate_evidence.len()
                );
            }
            Ok(report.exit_code())
        }
        "merge-orchestrate" => {
            let mut base: Option<String> = None;
            let mut candidate: Option<String> = None;
            let mut task_id: Option<String> = None;
            let mut task_owned_paths: Vec<String> = Vec::new();
            let mut generated_rules: Vec<GeneratorRule> = Vec::new();
            let mut human_authors: Vec<String> = Vec::new();
            let mut ci_signal: Option<CiReconciliationSignal> = None;
            let mut format = "text".to_string();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--base" if i + 1 < rest.len() => {
                        base = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--candidate" if i + 1 < rest.len() => {
                        candidate = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--task-id" if i + 1 < rest.len() => {
                        task_id = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    "--task-owned" if i + 1 < rest.len() => {
                        task_owned_paths.push(rest[i + 1].clone());
                        i += 2;
                    }
                    "--generated-rule" if i + 1 < rest.len() => {
                        let raw = &rest[i + 1];
                        let Some((pattern, command)) = raw.split_once('=') else {
                            return Err(format!(
                                "merge-orchestrate: --generated-rule expects <pattern>=<command>, got {raw:?}"
                            ));
                        };
                        generated_rules.push(GeneratorRule::new(pattern, command));
                        i += 2;
                    }
                    "--human-author" if i + 1 < rest.len() => {
                        human_authors.push(rest[i + 1].clone());
                        i += 2;
                    }
                    "--ci-signal" if i + 1 < rest.len() => {
                        ci_signal = Some(
                            CiReconciliationSignal::parse(&rest[i + 1])
                                .map_err(|e| e.to_string())?,
                        );
                        i += 2;
                    }
                    "--format" if i + 1 < rest.len() => {
                        format = rest[i + 1].clone();
                        i += 2;
                    }
                    other => {
                        return Err(format!(
                            "merge-orchestrate: unexpected argument {other:?}\nusage: forge-repo merge-orchestrate --base <ref> --candidate <ref> [--ci-signal reconciliation-needed|passed|failed] [--task-id <id>] [--task-owned <path>]... [--generated-rule <pattern>=<cmd>]... [--human-author <name>]... [--format json|text]"
                        ));
                    }
                }
            }
            if !matches!(format.as_str(), "json" | "text") {
                return Err(format!(
                    "merge-orchestrate: --format must be json or text, got {format:?}"
                ));
            }
            let base = base.ok_or("merge-orchestrate: --base is required")?;
            let candidate = candidate.ok_or("merge-orchestrate: --candidate is required")?;
            let mut scan = ConflictScanInput::new(base, candidate).map_err(|e| e.to_string())?;
            scan.task_id = task_id;
            scan.task_owned_paths = task_owned_paths;
            scan.generated_rules = generated_rules;
            scan.human_authors = human_authors;
            scan.validate().map_err(|e| e.to_string())?;

            let mut input = MergeOrchestrateInput::new(scan).map_err(|e| e.to_string())?;
            input.ci_signal = ci_signal;
            let report = svc.merge_orchestrate(&input).map_err(|e| e.to_string())?;
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "status={:?} planned_steps={} executed_steps={}",
                    report.status,
                    report.plan.steps.len(),
                    report.executed_steps.len()
                );
            }
            Ok(report.exit_code())
        }
        other => Err(format!("unknown subcommand `{other}`\n{}", usage())),
    }
}

fn env_str(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_opt_path(name: &str) -> Option<PathBuf> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn env_bool_default(name: &str, default: bool) -> Result<bool, String> {
    match env::var(name) {
        Err(_) => Ok(default),
        Ok(raw) if raw.trim() == "0" => Ok(false),
        Ok(raw) if raw.trim() == "1" => Ok(true),
        Ok(raw) => Err(format!("{name} must be 0 or 1, got {raw:?}")),
    }
}

struct RustAstArgs {
    root: Option<PathBuf>,
    format: String,
    min_lines: Option<usize>,
    max_lines: Option<usize>,
    spans: bool,
    all_files: bool,
}

fn parse_rust_ast_args(rest: &[String], usage_str: &str) -> Result<Option<RustAstArgs>, CliError> {
    let mut min_lines = None;
    let mut max_lines = None;
    let mut spans = false;
    let mut all_files = false;
    let mut root_args = Vec::new();
    let mut i = 0;

    while i < rest.len() {
        match rest[i].as_str() {
            "-h" | "--help" => return Ok(None),
            "--spans" => {
                spans = true;
                i += 1;
            }
            "--all-files" => {
                all_files = true;
                i += 1;
            }
            "--min-lines" | "--max-lines" => {
                let flag = rest[i].as_str();
                let Some(val) = rest.get(i + 1) else {
                    return Err(CliError::Usage(format!(
                        "{flag} requires a positive integer\n{usage_str}"
                    )));
                };
                let parsed: usize = val.parse().map_err(|_| {
                    CliError::Usage(format!(
                        "{flag} expects an integer, got {val:?}\n{usage_str}"
                    ))
                })?;
                if flag == "--min-lines" {
                    min_lines = Some(parsed);
                } else {
                    max_lines = Some(parsed);
                }
                i += 2;
            }
            _ => {
                root_args.push(rest[i].clone());
                i += 1;
            }
        }
    }

    match parse_root_args(&root_args, usage_str, true, false)? {
        RootParse::Help => Ok(None),
        RootParse::Parsed { root, format, .. } => Ok(Some(RustAstArgs {
            root,
            format,
            min_lines,
            max_lines,
            spans,
            all_files,
        })),
    }
}

fn is_source_file_for_line_check(rel_file: &str, all_files: bool) -> bool {
    all_files || rel_file.contains("/src/")
}

fn run_rust_ast_report(
    graph: &forge_repo_tools::WorkspaceGraph,
    opts: &RustAstArgs,
) -> Result<i32, CliError> {
    if opts.min_lines.is_none() && opts.max_lines.is_none() && !opts.spans {
        if opts.format == "json" {
            println!(
                "{}",
                serde_json::to_string_pretty(graph).map_err(|e| e.to_string())?
            );
        } else {
            println!(
                "{} crates, {} modules, {} missing, {} orphans, {} parse errors",
                graph.crates.len(),
                graph.modules.len(),
                graph.missing_modules.len(),
                graph.orphans.len(),
                graph.errors.len()
            );
        }
        return Ok(0);
    }

    let threshold = opts
        .max_lines
        .map(|m| m.saturating_add(1))
        .or(opts.min_lines)
        .unwrap_or(0);

    let mut matching: Vec<(&str, usize)> = graph
        .file_lines
        .iter()
        .filter(|(file, &lines)| {
            is_source_file_for_line_check(file, opts.all_files) && lines >= threshold
        })
        .map(|(file, &lines)| (file.as_str(), lines))
        .collect();
    matching.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    if opts.format == "json" {
        let entries: Vec<serde_json::Value> = matching
            .iter()
            .map(|(file, lines)| {
                let mut obj = serde_json::json!({ "file": file, "lines": lines });
                if opts.spans {
                    let mods: Vec<_> = graph.modules.values().filter(|m| m.file == *file).collect();
                    obj["modules"] = serde_json::to_value(mods).unwrap_or(serde_json::Value::Null);
                }
                obj
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&entries).map_err(|e| e.to_string())?
        );
    } else {
        for (file, lines) in &matching {
            println!("{lines:>5}  {file}");
            if opts.spans {
                for m in graph.modules.values().filter(|m| m.file == *file) {
                    for it in &m.items {
                        let span = it.end_line.saturating_sub(it.line) + 1;
                        if span >= 20 {
                            println!(
                                "         item {} {} L{}..={} ({}L)",
                                it.kind, it.name, it.line, it.end_line, span
                            );
                        }
                    }
                    for imp in &m.impls {
                        let header = match &imp.trait_name {
                            Some(tr) => format!("impl {tr} for {}", imp.target),
                            None => format!("impl {}", imp.target),
                        };
                        let imp_span = imp.end_line.saturating_sub(imp.line) + 1;
                        println!(
                            "         {header} L{}..={} ({imp_span}L)",
                            imp.line, imp.end_line
                        );
                        for meth in &imp.methods {
                            let mspan = meth.end_line.saturating_sub(meth.line) + 1;
                            println!(
                                "           fn {} L{}..={} ({mspan}L)",
                                meth.name, meth.line, meth.end_line
                            );
                        }
                    }
                }
            }
        }
        if let Some(max) = opts.max_lines {
            println!(
                "rust-ast max-lines check (limit {max}): {} file(s) over limit",
                matching.len()
            );
        } else {
            println!("{} file(s) matching", matching.len());
        }
    }

    if let Some(_max) = opts.max_lines {
        if !matching.is_empty() {
            return Ok(1);
        }
    }
    Ok(0)
}

fn usage() -> String {
    "usage: forge-repo <rust-ast|check-imports|check-core-layers|check-deps|check-process-exec|fmt|fmt-check|portal-style-check|ast-yaml|affected|affected-plan-check|dead-code|cargo|ui|ui-qa|pin-check|conflict-scan|pin-refresh|merge-orchestrate> [args]".into()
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
