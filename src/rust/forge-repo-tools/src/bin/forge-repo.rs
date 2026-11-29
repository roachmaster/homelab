//! Thin CLI entrypoint for `forge-repo` (composition root over `forge-repo-tools`).

use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{
    register_repo_tools, AffectedOptions, CargoHelperOptions, DeadCodeOptions, FmtOptions,
    RepoToolsConfig, SystemQaDriver,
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

fn run() -> Result<i32, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(subcmd) = args.first().map(String::as_str) else {
        return Err(usage());
    };
    let rest = &args[1..];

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
            let mut format = "text".to_string();
            let mut root: Option<PathBuf> = None;
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == "--format" && i + 1 < rest.len() {
                    format = rest[i + 1].clone();
                    i += 2;
                } else {
                    root = Some(PathBuf::from(&rest[i]));
                    i += 1;
                }
            }
            let graph = svc
                .build_rust_ast(root.as_deref())
                .map_err(|e| e.to_string())?;
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&graph).map_err(|e| e.to_string())?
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
            Ok(0)
        }
        "check-imports" => {
            let mut strict = false;
            let mut format = "text".to_string();
            let mut root: Option<PathBuf> = None;
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == "--strict" {
                    strict = true;
                    i += 1;
                } else if rest[i] == "--format" && i + 1 < rest.len() {
                    format = rest[i + 1].clone();
                    i += 2;
                } else {
                    root = Some(PathBuf::from(&rest[i]));
                    i += 1;
                }
            }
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
            let root = rest.first().map(PathBuf::from);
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
            let root = rest.first().map(PathBuf::from);
            let report = svc
                .check_dependencies(root.as_deref())
                .map_err(|e| e.to_string())?;
            for msg in &report.messages {
                println!("{msg}");
            }
            Ok(0)
        }
        "check-process-exec" => {
            let root = rest.first().map(PathBuf::from);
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
                "Process-exec guard: 0 error(s) ({} allowlisted sites across {} files)",
                report.total_sites(),
                report.seen.len()
            );
            Ok(0)
        }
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

fn usage() -> String {
    "usage: forge-repo <rust-ast|check-imports|check-core-layers|check-deps|check-process-exec|fmt|fmt-check|portal-style-check|ast-yaml|affected|affected-plan-check|dead-code|cargo|ui|ui-qa> [args]".into()
}

fn main() -> ExitCode {
    match run() {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => ExitCode::from(code.clamp(1, 255) as u8),
        Err(err) => {
            eprintln!("forge-repo: {err}");
            ExitCode::FAILURE
        }
    }
}
