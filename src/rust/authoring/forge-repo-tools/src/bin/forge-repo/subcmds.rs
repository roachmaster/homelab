use super::{delivery_subcmds::run_delivery_subcmd, env_bool, usage};
use forge_repo_tools::{
    parse_and_check_test_summary, split_shell_words, AffectedOptions, CargoHelperOptions,
    CiReconciliationSignal, ConflictScanInput, DeadCodeOptions, FmtOptions, GateSpec,
    GeneratorRule, MainTipSource, MergeOrchestrateInput, PinCheckInput, PinContext,
    PinRefreshActor, PinRefreshInput, SystemQaDriver,
};
use std::env;
use std::path::PathBuf;

pub(super) fn run_other_subcmd(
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
                    "usage: forge-repo affected <build|check|test|check-portal-ui> [--changed-file PATH ...] [--main] [--dry-run]"
                        .into(),
                );
            };
            let mut explicit_files = Vec::new();
            let mut main = false;
            let mut dry_run = env_bool("DRY_RUN")?;
            let mut i = 1;
            while i < rest.len() {
                if rest[i] == "--changed-file" && i + 1 < rest.len() {
                    explicit_files.push(rest[i + 1].clone());
                    i += 2;
                } else if rest[i] == "--main" {
                    main = true;
                    i += 1;
                } else if rest[i] == "--dry-run" {
                    dry_run = true;
                    i += 1;
                } else {
                    return Err(format!("affected: unexpected argument {:?}", rest[i]));
                }
            }
            let opts = AffectedOptions {
                mode: mode.to_string(),
                scope: if main {
                    "main".into()
                } else {
                    env_str("SCOPE", "all")
                },
                base_ref: if main {
                    "HEAD^1..HEAD".into()
                } else {
                    env_str("BASE_REF", "HEAD")
                },
                include_dev: env_bool("INCLUDE_DEV")?,
                dry_run,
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
                    let (assets, _) = svc.build_ui_assets().map_err(|e| e.to_string())?;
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
        "game-cook" => {
            let mut out_dir: Option<PathBuf> = None;
            let mut archive: Option<String> = env::var("FORGE_COOKED_REPLAY_ARCHIVE").ok();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--out" if i + 1 < rest.len() => {
                        out_dir = Some(PathBuf::from(&rest[i + 1]));
                        i += 2;
                    }
                    "--archive" if i + 1 < rest.len() => {
                        archive = Some(rest[i + 1].clone());
                        i += 2;
                    }
                    other => {
                        return Err(format!(
                            "game-cook: unexpected argument {other:?}\nusage: forge-repo game-cook [--out <PATH>] [--archive <PATH>]"
                        ));
                    }
                }
            }
            let cooked = svc
                .cook_game_assets(out_dir.as_deref(), archive.as_deref())
                .map_err(|e| e.to_string())?;
            println!("GAME_ASSETS {}", cooked.display());
            Ok(0)
        }
        "release-assets" => {
            let archive = env::var("FORGE_COOKED_REPLAY_ARCHIVE").ok();
            let assets = match rest {
                [] => svc.build_release_assets(archive.as_deref()),
                [mode] if mode == "--prebuilt" => {
                    let target = env_opt_path("CARGO_TARGET_DIR")
                        .ok_or("release-assets --prebuilt requires CARGO_TARGET_DIR")?;
                    svc.release_assets_prebuilt(&target, archive.as_deref())
                }
                _ => return Err("usage: forge-repo release-assets [--prebuilt]".into()),
            }
            .map_err(|e| e.to_string())?;
            println!("PASS: deterministic generated assets, JavaScript grammar, real WASM ABI, isolated worker faults, input-presentation checks and cooked game-assets bundle");
            println!("ASSETS {}", assets.display());
            Ok(0)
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
        "check-test-summary" => {
            let mut file: Option<PathBuf> = None;
            let mut min_passed = 1usize;
            let mut max_ignored = 0usize;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--file" if i + 1 < rest.len() => {
                        file = Some(PathBuf::from(&rest[i + 1]));
                        i += 2;
                    }
                    "--min-passed" if i + 1 < rest.len() => {
                        min_passed = rest[i + 1]
                            .parse::<usize>()
                            .map_err(|_| format!("invalid --min-passed value {:?}", rest[i + 1]))?;
                        i += 2;
                    }
                    "--max-ignored" if i + 1 < rest.len() => {
                        max_ignored = rest[i + 1].parse::<usize>().map_err(|_| {
                            format!("invalid --max-ignored value {:?}", rest[i + 1])
                        })?;
                        i += 2;
                    }
                    other => {
                        return Err(format!(
                            "check-test-summary: unexpected argument {other:?}\nusage: forge-repo check-test-summary [--file <PATH>] [--min-passed <N>] [--max-ignored <M>]"
                        ));
                    }
                }
            }
            let summary = match file {
                Some(path) => svc
                    .check_test_summary_file(&path, min_passed, max_ignored)
                    .map_err(|e| e.to_string())?,
                None => {
                    let stdin_text = std::io::read_to_string(std::io::stdin())
                        .map_err(|e| format!("failed to read stdin: {e}"))?;
                    parse_and_check_test_summary(&stdin_text, min_passed, max_ignored)
                        .map_err(|e| e.to_string())?
                }
            };
            println!(
                "Test summary OK: {} suite(s), {} passed, {} failed, {} ignored",
                summary.suites, summary.passed, summary.failed, summary.ignored
            );
            Ok(0)
        }
        other => match run_delivery_subcmd(svc, other, rest)? {
            Some(code) => Ok(code),
            None => Err(format!("unknown subcommand `{other}`\n{}", usage())),
        },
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
