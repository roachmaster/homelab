//! CI/CD audit and graph integrity regression tests (ported from `test_cicd_audit_regressions.py`).

use forge_repo_tools::affected_build::select_main_affected;
use forge_repo_tools::{
    build_compiler_profiles, detect_ast_baseline_changed_files, load_yaml_strict,
    select_one_hop_affected, validate_graph_schema,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(4)
        .unwrap()
        .to_path_buf()
}

#[test]
fn strict_yaml_rejects_all_duplicate_key_forms() {
    let duplicates = [
        "complete: true\ncomplete: false\n",
        "outer:\n  complete: true\n  complete: false\n",
        "- complete: true\n  complete: false\n",
        "{complete: true, complete: false}\n",
        "{\"complete\": true, \"complete\": false}\n",
        "outer: {\"complete\": true, \"complete\": false}\n",
    ];
    for text in duplicates {
        let err =
            load_yaml_strict(text).expect_err(&format!("expected duplicate error for {text}"));
        assert!(
            err.to_string().contains("duplicate"),
            "unexpected error for {text}: {err}"
        );
    }
}

#[test]
fn dangling_graph_edge_endpoints_are_rejected() {
    let mut graph = json!({
        "format_version": 1,
        "complete": true,
        "modules": [{
            "id": "crate:real",
            "kind": "rust_crate",
            "path": "src/rust/real",
            "files": []
        }],
        "edges": []
    });
    validate_graph_schema(&graph, "test").unwrap();

    for (src, dst) in [
        ("crate:real", "crate:missing"),
        ("crate:missing", "crate:real"),
    ] {
        graph["edges"] = json!([{"from": src, "to": dst, "kind": "normal"}]);
        let err = validate_graph_schema(&graph, "test").unwrap_err();
        assert!(
            err.to_string().contains("unknown module"),
            "unexpected error: {err}"
        );
    }
}

#[test]
fn deploy_tree_contains_no_python_runtime_or_unit_invocations() {
    let deploy = repo_root().join("src/resources/deploy");
    assert!(deploy.is_dir(), "src/resources/deploy/ must exist");
    let mut stack = vec![deploy];
    let banned_exts = ["py", "whl", "pyc", "pyo", "pyz"];
    let banned_names = [
        "Pipfile",
        "Pipfile.lock",
        "pyproject.toml",
        "requirements.txt",
        "requirements-mail-tokenizer.txt",
    ];

    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            assert!(
                !banned_exts.contains(&ext),
                "unexpected Python artifact in src/resources/deploy/: {}",
                path.display()
            );
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            assert!(
                !banned_names.contains(&name),
                "unexpected Python dependency manifest in src/resources/deploy/: {}",
                path.display()
            );
            if ext == "service" || ext == "timer" {
                let text = fs::read_to_string(&path).unwrap();
                for line in text.lines() {
                    if line.starts_with("ExecStart=")
                        || line.starts_with("ExecStartPre=")
                        || line.starts_with("ExecReload=")
                        || line.starts_with("ExecStop=")
                    {
                        assert!(
                            !line.contains("python") && !line.contains(".py"),
                            "systemd unit invokes Python in {}: {line}",
                            path.display()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn every_required_hosted_check_runs_for_all_pull_request_paths() {
    let root = repo_root();
    let source = fs::read_to_string(
        root.join("src/rust/runtime/forge-work/publication/src/verification.rs"),
    )
    .unwrap();
    let decl = source
        .split("DEFAULT_REQUIRED_HOSTED_CHECKS")
        .nth(1)
        .unwrap()
        .split("];")
        .next()
        .unwrap();
    let literals: Vec<&str> = decl
        .split('"')
        .enumerate()
        .filter_map(|(i, part)| (i % 2 == 1).then_some(part))
        .collect();
    assert!(!literals.is_empty() && literals.len().is_multiple_of(3));

    for chunk in literals.chunks_exact(3) {
        let (wf_path, wf_name, job_name) = (chunk[0], chunk[1], chunk[2]);
        let yaml_text = fs::read_to_string(root.join(wf_path)).unwrap();
        let workflow = load_yaml_strict(&yaml_text).unwrap();
        let events = workflow
            .get("on")
            .or_else(|| workflow.get("true"))
            .expect("workflow must have `on` key");
        let events_obj = events.as_object().expect("`on` must be a mapping");
        assert!(
            events_obj.contains_key("pull_request"),
            "{wf_path} missing pull_request trigger"
        );
        let pr_cfg = &events_obj["pull_request"];
        assert!(
            pr_cfg.is_null() || pr_cfg.as_object().is_some_and(|m| m.is_empty()),
            "{wf_path} pull_request trigger must be unfiltered, got {pr_cfg}"
        );
        assert!(
            !events_obj.contains_key("pull_request_target"),
            "{wf_path} must not use pull_request_target"
        );
        assert_eq!(workflow["name"].as_str(), Some(wf_name));
        let job = workflow["jobs"]
            .as_object()
            .and_then(|j| j.get(job_name))
            .unwrap_or_else(|| panic!("{wf_path} missing job {job_name}"));
        let job_if = job.get("if").and_then(|v| v.as_str()).unwrap_or("");
        assert!(
            !job_if.contains("!= 'pull_request'") && !job_if.contains("!= \"pull_request\""),
            "{wf_path} required PR job {job_name} must not skip pull_request via if: {job_if}"
        );
    }
}

fn verify_honest_browser_workflow(workflow: &Value) -> Result<(), String> {
    let jobs = workflow["jobs"]
        .as_object()
        .ok_or_else(|| "workflow missing jobs".to_string())?;
    let harness = jobs
        .get("browser-harness")
        .ok_or_else(|| "missing browser-harness job".to_string())?;
    if let Some(cond) = harness.get("if").and_then(|v| v.as_str()) {
        if cond.contains("pull_request") {
            return Err(format!("browser-harness must run on pull_request: {cond}"));
        }
    }
    let harness_steps = harness["steps"]
        .as_array()
        .ok_or_else(|| "browser-harness missing steps".to_string())?;
    let mut ran_ui_qa_check = false;
    for step in harness_steps {
        let run = step.get("run").and_then(|v| v.as_str()).unwrap_or("");
        if run.contains("npm ci") || run.contains("google-chrome") || run.contains("make ui-qa\n") {
            return Err("browser-harness must not install npm/Chrome or run full ui-qa".into());
        }
        if run.contains("make ui-qa-check") {
            ran_ui_qa_check = true;
        }
    }
    if !ran_ui_qa_check {
        return Err("browser-harness must run make ui-qa-check".into());
    }

    let real = jobs
        .get("real-browser")
        .ok_or_else(|| "missing real-browser job".to_string())?;
    let real_if = real.get("if").and_then(|v| v.as_str()).unwrap_or("");
    if real_if != "github.event_name != 'pull_request'" {
        return Err(format!(
            "real-browser must gate at job level with `github.event_name != 'pull_request'`, got `{real_if}`"
        ));
    }
    let real_steps = real["steps"]
        .as_array()
        .ok_or_else(|| "real-browser missing steps".to_string())?;
    let ui_qa_step = real_steps
        .iter()
        .find(|step| {
            step.get("run")
                .and_then(|v| v.as_str())
                .is_some_and(|r| r.contains("make ui-qa"))
        })
        .ok_or_else(|| "real-browser missing `make ui-qa` step".to_string())?;
    if ui_qa_step.get("if").is_some() {
        return Err(
            "real-browser `make ui-qa` step must run unconditionally without step `if`".into(),
        );
    }
    Ok(())
}

#[test]
fn ide_browser_workflow_splits_pr_harness_from_main_real_browser() {
    let wf_text =
        fs::read_to_string(repo_root().join(".github/workflows/ide-ui-browser.yml")).unwrap();
    let workflow = load_yaml_strict(&wf_text).unwrap();
    verify_honest_browser_workflow(&workflow)
        .expect("ide-ui-browser.yml must honestly separate browser-harness and real-browser");

    // Proof of failure: old silent-green pattern where real-browser runs on PRs but skips ui-qa.
    let silent_green = load_yaml_strict(
        r#"
name: IDE browser acceptance
jobs:
  real-browser:
    steps:
      - run: make ui-qa-check
      - if: github.event_name != 'pull_request'
        run: make ui-qa
"#,
    )
    .unwrap();
    assert!(
        verify_honest_browser_workflow(&silent_green).is_err(),
        "silent-green real-browser PR job must be rejected"
    );

    // Proof of failure: browser-harness installing Chrome / npm on PRs.
    let bloated_harness = load_yaml_strict(
        r#"
name: IDE browser acceptance
jobs:
  browser-harness:
    steps:
      - run: npm ci --ignore-scripts && google-chrome --version
      - run: make ui-qa-check
  real-browser:
    if: github.event_name != 'pull_request'
    steps:
      - run: make ui-qa
"#,
    )
    .unwrap();
    assert!(
        verify_honest_browser_workflow(&bloated_harness).is_err(),
        "browser-harness installing Chrome or npm must be rejected"
    );
}

#[test]
fn baseline_diff_detects_global_and_dev_edges_and_compiler_profiles() {
    let base = json!({
        "format_version": 1,
        "complete": true,
        "global_files": {"Makefile": "aaa", "src/rust/Cargo.lock": "bbb"},
        "modules": [
            {"id": "crate:a", "kind": "rust_crate", "path": "src/rust/a", "content_sha256": "1", "portal_member": false, "files": [{"path": "src/rust/a/src/lib.rs", "sha256": "1"}]},
            {"id": "crate:b", "kind": "rust_crate", "path": "src/rust/b", "content_sha256": "2", "portal_member": false, "files": [{"path": "src/rust/b/src/lib.rs", "sha256": "2"}]}
        ],
        "edges": [{"from": "crate:b", "to": "crate:a", "kind": "dev"}]
    });
    let mut cur = base.clone();
    cur["global_files"]["Makefile"] = Value::String("zzz".into());
    let changed = detect_ast_baseline_changed_files(&base, &cur).unwrap();
    assert_eq!(changed, vec!["Makefile".to_string()]);

    let build_plan = select_one_hop_affected(
        &base,
        &["src/rust/a/src/lib.rs".into()],
        None,
        "build",
        "all",
        false,
        Path::new("/repo"),
    )
    .unwrap();
    assert_eq!(build_plan["direct_dependents"], json!([]));

    let test_plan = select_one_hop_affected(
        &base,
        &["src/rust/a/src/lib.rs".into()],
        None,
        "test",
        "all",
        false,
        Path::new("/repo"),
    )
    .unwrap();
    assert_eq!(test_plan["direct_dependents"], json!(["crate:b"]));

    let profiles = build_compiler_profiles(
        Path::new("/repo/src/rust/Cargo.toml"),
        "portal",
        Some(&["forge-portal-web".into(), "forge-core".into()]),
    )
    .unwrap();
    assert_eq!(profiles.len(), 3);
    assert_eq!(profiles[2].name, "wasm32-forge-portal-web");
}

fn affected_crate(name: &str) -> Value {
    json!({
        "id": format!("crate:{name}"),
        "kind": "rust_crate",
        "path": format!("src/rust/{name}"),
        "files": [{"path": format!("src/rust/{name}/src/lib.rs")}],
    })
}

#[test]
fn main_affected_reaches_surviving_consumers_of_a_deleted_crate_using_baseline_edges() {
    let removed = affected_crate("adapter");
    let service = affected_crate("service");
    let api = affected_crate("api");
    let unrelated = affected_crate("unrelated");
    let baseline = json!({
        "format_version": 1,
        "complete": true,
        "modules": [removed, service, api, unrelated],
        "edges": [{"from": "crate:service", "to": "crate:adapter", "kind": "build"}],
    });
    let current = json!({
        "format_version": 1,
        "complete": true,
        "modules": [service, api, unrelated],
        "edges": [{"from": "crate:api", "to": "crate:service", "kind": "dev"}],
    });

    let plan = select_main_affected(
        &current,
        &["src/rust/adapter/src/lib.rs".into()],
        Some(&baseline),
        Path::new("/repo"),
    )
    .unwrap();
    assert_eq!(plan["deleted_modules"], json!(["crate:adapter"]));
    assert_eq!(plan["changed_modules"], json!([]));
    assert_eq!(plan["direct_dependents"], json!(["crate:service"]));
    assert_eq!(plan["transitive_dependents"], json!(["crate:api"]));
    assert_eq!(plan["selected_rust_crates"], json!(["api", "service"]));
    assert_eq!(plan["conservative_invalidation"], false);
    assert_eq!(
        plan["commands"],
        json!([{
            "kind": "cargo",
            "argv": [
                "cargo", "build", "--manifest-path", "/repo/src/rust/Cargo.toml", "--offline",
                "--locked", "--all-targets", "-p", "api", "-p", "service", "--all-features"
            ],
        }])
    );
}

#[test]
fn main_affected_rejects_a_dangling_dependency_in_the_baseline_graph() {
    let service = affected_crate("service");
    let current = json!({
        "format_version": 1,
        "complete": true,
        "modules": [service],
        "edges": [],
    });
    let mut baseline = current.clone();
    baseline["edges"] = json!([{"from": "crate:service", "to": "crate:missing", "kind": "normal"}]);
    let error = select_main_affected(
        &current,
        &["src/rust/service/src/lib.rs".into()],
        Some(&baseline),
        Path::new("/repo"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("AST baseline graph"));
    assert!(error.to_string().contains("references unknown module"));
}

#[test]
fn pr_fast_gate_uses_rust_forge_repo_without_inline_python() {
    let wf_text = fs::read_to_string(repo_root().join(".github/workflows/rust.yml")).unwrap();
    let wf = load_yaml_strict(&wf_text).unwrap();
    let steps = wf["jobs"]["pr-fast-gate"]["steps"].as_array().unwrap();
    let selective = steps
        .iter()
        .find(|s| s["name"] == "Run strictly 1-hop direct-dependent build and test")
        .expect("selective step must exist");
    let run = selective["run"].as_str().unwrap();
    assert!(run.contains("forge-repo -- affected"));
    assert!(run.contains("forge-repo -- affected-plan-check"));
    assert!(
        run.contains("check_rc\" -eq 4") && run.contains("make ci"),
        "pr-fast-gate must fall back to full make ci on invalidation exit 4"
    );
    assert!(!run.contains("python3"));
}

#[test]
fn repository_contains_zero_python_source_files() {
    let root = repo_root();
    let mut stack = vec![root.clone()];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if matches!(
                name_s.as_ref(),
                ".git" | "target" | "node_modules" | "__pycache__" | ".venv"
            ) {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("py") {
                found.push(path.strip_prefix(&root).unwrap().display().to_string());
            }
        }
    }
    assert!(
        found.is_empty(),
        "Python files must not remain in the repository: {found:?}"
    );
}

#[test]
fn process_exec_guard_is_wired_and_ci_runs_hygiene_before_compile() {
    let makefile = fs::read_to_string(repo_root().join("Makefile")).unwrap();
    let ci_section = makefile
        .split("\nci:")
        .nth(1)
        .and_then(|rest| rest.split("\nbackend-suites:").next())
        .expect("Makefile ci: section exists");
    let hy_pos = ci_section
        .find("$(MAKE) check-process-exec")
        .expect("check-process-exec must run in make ci");
    let reach_pos = ci_section
        .find("$(MAKE) check-reachability")
        .expect("check-reachability must run in make ci");
    let cred_pos = ci_section
        .find("$(MAKE) check-credential-parity")
        .expect("check-credential-parity must run in make ci");
    let build_pos = ci_section
        .find("$(MAKE) build")
        .expect("make ci must invoke build");
    assert!(
        hy_pos < build_pos && reach_pos < build_pos && cred_pos < build_pos,
        "static guards must run before workspace build in make ci"
    );

    let verified_section = makefile
        .split("\nci-verified:")
        .nth(1)
        .and_then(|rest| rest.split("\nci-main:").next())
        .expect("Makefile ci-verified: section exists");
    let ci_pos = verified_section
        .find("$(MAKE) ci")
        .expect("ci-verified must run ci");
    let pre_pos = verified_section
        .find("$(MAKE) ci-preflight")
        .expect("ci-verified must run ci-preflight");
    assert!(
        ci_pos < pre_pos,
        "ci-verified must run static hygiene and ci before ci-preflight"
    );

    let wf_text = fs::read_to_string(repo_root().join(".github/workflows/rust.yml")).unwrap();
    let wf = load_yaml_strict(&wf_text).unwrap();
    let steps = wf["jobs"]["pr-fast-gate"]["steps"].as_array().unwrap();
    let hygiene = steps
        .iter()
        .find(|s| s["name"] == "Formatting, portal style, and DAG guard")
        .expect("hygiene step exists");
    let hygiene_run = hygiene["run"].as_str().unwrap();
    assert!(
        hygiene_run.contains("make check-process-exec"),
        "pr-fast-gate must invoke make check-process-exec"
    );
    assert!(
        hygiene_run.contains("make check-reachability"),
        "pr-fast-gate must invoke make check-reachability"
    );
    assert!(
        hygiene_run.contains("make check-credential-parity"),
        "pr-fast-gate must invoke make check-credential-parity"
    );
}

#[test]
fn check_imports_runs_in_strict_mode() {
    let makefile = fs::read_to_string(repo_root().join("Makefile")).unwrap();
    let section = makefile
        .split("\ncheck-imports:")
        .nth(1)
        .and_then(|rest| rest.split("\nbuild-affected:").next())
        .expect("Makefile check-imports: target exists");
    assert!(
        section.contains("check-imports --strict"),
        "Makefile check-imports target must pass --strict"
    );
}

#[test]
fn toolchain_is_pinned_and_default_and_minimal_lints_are_wired() {
    let toolchain = fs::read_to_string(repo_root().join("rust-toolchain.toml"))
        .expect("rust-toolchain.toml must exist");
    assert!(
        toolchain.contains("channel = \"1.97.1\""),
        "rust-toolchain.toml must pin exact Rust version"
    );
    assert!(
        !toolchain.contains("channel = \"stable\""),
        "rust-toolchain.toml must not use unpinned stable"
    );
    assert!(forge_repo_tools::GLOBAL_TRACKED_FILES.contains(&"rust-toolchain.toml"));
    assert!(forge_repo_tools::GLOBAL_INVALIDATION_FILES.contains(&"rust-toolchain.toml"));

    for rel in [
        ".github/workflows/rust.yml",
        ".github/workflows/ide-ui-browser.yml",
    ] {
        let wf = fs::read_to_string(repo_root().join(rel)).unwrap();
        assert!(
            !wf.contains("RUSTUP_TOOLCHAIN: stable") && !wf.contains("toolchain install stable"),
            "{rel} must not use unpinned stable toolchain"
        );
    }

    let makefile = fs::read_to_string(repo_root().join("Makefile")).unwrap();
    let ci_section = makefile
        .split("\nci:")
        .nth(1)
        .and_then(|rest| rest.split("\nbackend-suites:").next())
        .expect("Makefile ci: section exists");
    assert!(
        ci_section.contains("lint PACKAGE= FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=0"),
        "make ci must run default-features workspace lint"
    );
    assert!(
        ci_section.contains(
            "test lint PACKAGE=forge-local FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=1"
        ),
        "make ci must run clippy on forge-local bare"
    );
    assert!(
        ci_section.contains(
            "test lint PACKAGE=forge-clients FEATURES=node ALL_FEATURES=0 NO_DEFAULT_FEATURES=1"
        ),
        "make ci must run clippy on forge-clients node"
    );
}

#[test]
fn main_backend_suites_enforces_test_summary_and_pg_fixture_centralizes_require_env() {
    let makefile = fs::read_to_string(repo_root().join("Makefile")).unwrap();
    let section = makefile
        .split("\nbackend-suites:")
        .nth(1)
        .and_then(|rest| rest.split("\nci-preflight:").next())
        .expect("Makefile backend-suites: section exists");
    assert!(
        section.contains("check-test-summary")
            && section.contains("--min-passed 1")
            && section.contains("--max-ignored 0"),
        "Makefile backend-suites must enforce non-zero passed and zero ignored tests"
    );

    let pg_root = repo_root().join("src/rust/runtime/forge-postgres");
    let fixture_sources = [
        pg_root.join("src/io_client/tests/pg_fixture.rs"),
        pg_root.join("src/io_client/tests/pg_fixture_checks.rs"),
    ];
    for subdir in ["src", "tests"] {
        let mut stack = vec![pg_root.join(subdir)];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
                    && !fixture_sources.contains(&path)
                {
                    let text = fs::read_to_string(&path).unwrap();
                    assert!(
                        !text.contains("FORGE_REQUIRE_DISPOSABLE_POSTGRES"),
                        "redundant per-test FORGE_REQUIRE_DISPOSABLE_POSTGRES check in {}",
                        path.display()
                    );
                }
            }
        }
    }
}

#[test]
fn backend_suites_runs_forge_postgres_bdd_boot_with_summary_guard() {
    let makefile = fs::read_to_string(repo_root().join("Makefile")).unwrap();
    let section = makefile
        .split("\nbackend-suites:")
        .nth(1)
        .and_then(|rest| rest.split("\nci-preflight:").next())
        .expect("Makefile backend-suites: section exists");
    assert!(
        section.contains("-p forge-scene --test bdd_forge_postgres_boot"),
        "backend-suites must run the PostgreSQL boot and CRUD BDD target"
    );
    assert!(
        section.matches("check-test-summary").count() >= 2,
        "backend-suites must validate both main and branch bdd_boot test summaries"
    );
}

fn verify_push_triggers_unfiltered_without_retired_python(
    workflow: &Value,
    raw: &str,
) -> Result<(), String> {
    if raw.contains("src/python/") {
        return Err("workflow still references retired src/python/ paths".into());
    }
    let events = workflow
        .get("on")
        .or_else(|| workflow.get("true"))
        .and_then(|v| v.as_object())
        .ok_or_else(|| "workflow missing `on` mapping".to_string())?;
    let push = events
        .get("push")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "workflow missing `on.push` mapping".to_string())?;
    if push.contains_key("paths") || push.contains_key("paths-ignore") {
        return Err("on.push must not filter paths on main CI workflows".into());
    }
    Ok(())
}

#[test]
fn push_triggers_are_unfiltered_and_main_portal_export_is_enforced() {
    let root = repo_root();
    for rel in [
        ".github/workflows/rust.yml",
        ".github/workflows/ide-ui-browser.yml",
    ] {
        let raw = fs::read_to_string(root.join(rel)).unwrap();
        let workflow = load_yaml_strict(&raw).unwrap();
        verify_push_triggers_unfiltered_without_retired_python(&workflow, &raw)
            .unwrap_or_else(|e| panic!("{rel} failed check: {e}"));
    }

    // Proof of failure: push path filter or retired src/python/** reference must be rejected.
    let stale_paths_wf = load_yaml_strict(
        "name: stale\non:\n  push:\n    branches: [main]\n    paths: ['src/rust/**']\njobs:\n  check:\n    runs-on: ubuntu-24.04\n",
    )
    .unwrap();
    assert!(verify_push_triggers_unfiltered_without_retired_python(&stale_paths_wf, "").is_err());
    let retired_python_wf =
        "name: py\non:\n  push:\n    branches: [main]\n# src/python/game-assets/**\n";
    let retired_yaml = load_yaml_strict(retired_python_wf).unwrap();
    assert!(verify_push_triggers_unfiltered_without_retired_python(
        &retired_yaml,
        retired_python_wf
    )
    .is_err());

    let admission =
        fs::read_to_string(root.join("src/rust/ci/forge-ci/src/verifier/admission/admit.rs"))
            .unwrap();
    assert!(
        admission.contains("portal_artifact_export_required_on_main"),
        "verifier admission must fail closed when main omits portal_artifact_export"
    );
    let host = fs::read_to_string(root.join("src/rust/ci/forge-ci/src/verifier/host/lifecycle.rs"))
        .unwrap();
    assert!(
        host.contains("portal_artifact_export_required_on_main"),
        "verifier host must enforce portal_artifact_export on main"
    );
    let setup =
        fs::read_to_string(root.join("src/rust/ci/forge-ci/src/verifier/bundle/pipeline.rs"))
            .unwrap();
    assert!(
        setup.contains("config[\"portal_artifact_export\"] = json!(true);"),
        "forge-ci verifier bundle pipeline config must unconditionally enable portal_artifact_export for native main"
    );
}
