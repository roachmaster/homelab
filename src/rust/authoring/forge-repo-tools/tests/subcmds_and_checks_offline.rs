//! Batch 2 offline tests for `forge-repo-tools` subcmds, dead_code, check_imports,
//! check_core_layers, and affected_build.

use forge_repo_tools::{
    build_compiler_profiles, check_core_layers, check_imports::check_workspace_imports,
    run_affected, AffectedOptions, SystemRepoFs, SystemRepoProcess,
};
use std::path::Path;
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_forge-repo"))
}

#[test]
fn forge_repo_subcmds_and_usage_branches_exercise_cli_paths() {
    let dir = std::env::temp_dir().join(format!("frepo-b2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let bad_json = dir.join("bad.json");
    std::fs::write(&bad_json, "not-json").unwrap();
    let plan_yaml = dir.join("plan.yaml");
    std::fs::write(&plan_yaml, "mode: build\ndeferred: false\n").unwrap();

    let cp_path = dir.join("cp.json");
    let cases: Vec<Vec<&str>> = vec![
        vec!["affected"],
        vec!["affected", "build", "--bogus"],
        vec!["affected-plan-check"],
        vec!["affected-plan-check", plan_yaml.to_str().unwrap(), "build"],
        vec!["cargo"],
        vec!["ui"],
        vec!["ui", "serve"],
        vec!["record-takeover"],
        vec!["record-takeover", "--format", "xml"],
        vec!["record-takeover", "--checkpoint", cp_path.to_str().unwrap()],
        vec![
            "record-takeover",
            "--checkpoint",
            cp_path.to_str().unwrap(),
            "--request",
            bad_json.to_str().unwrap(),
        ],
        vec!["pre-ci-gate", "--bogus"],
        vec!["release-procedure", "--bogus"],
        vec!["ast-yaml", "--bogus"],
        vec!["dead-code", "--help"],
    ];
    for args in cases {
        let _ = bin().args(args).output().unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dead_code_profiles_and_synthetic_workspace_guards_run_offline() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let all = build_compiler_profiles(&manifest, "all", None).unwrap();
    assert!(!all.is_empty());
    let portal = build_compiler_profiles(&manifest, "portal", None).unwrap();
    assert!(!portal.is_empty());
    let changed = build_compiler_profiles(&manifest, "all", Some(&["forge-core".into()])).unwrap();
    assert!(!changed.is_empty());
    assert!(build_compiler_profiles(&manifest, "invalid", None).is_err());

    // Synthetic minimal Rust workspace to cover check_imports, check_core_layers, affected_build
    let root = std::env::temp_dir().join(format!("frepo-syn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let crate_src = root.join("src/rust/kernel/forge-core/src");
    std::fs::create_dir_all(&crate_src).unwrap();
    std::fs::write(
        root.join("src/rust/Cargo.toml"),
        "[workspace]\nmembers = [\"kernel/forge-core\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/rust/kernel/forge-core/Cargo.toml"),
        "[package]\nname = \"forge-core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        crate_src.join("lib.rs"),
        "pub mod alpha;\npub mod beta;\npub use beta::B;\n",
    )
    .unwrap();
    std::fs::write(crate_src.join("alpha.rs"), "pub struct A;\n").unwrap();
    std::fs::write(
        crate_src.join("beta.rs"),
        "use crate::alpha::A;\npub struct B(pub A);\n",
    )
    .unwrap();

    let fs = SystemRepoFs;
    let proc = SystemRepoProcess;
    let _ = check_workspace_imports(&fs, &root.join("src/rust"));
    let _ = check_core_layers::check_core_layers(&fs, &root.join("src/rust"));
    let _ = run_affected(
        &fs,
        &proc,
        &root,
        &AffectedOptions {
            mode: "build".into(),
            scope: "all".into(),
            base_ref: "HEAD".into(),
            include_dev: false,
            dry_run: true,
            allow_global: false,
            refresh_ast: true,
            ast_out: Some(root.join("ast.yaml")),
            ast_baseline: None,
            plan_out: Some(root.join("plan.yaml")),
            explicit_files: vec!["src/rust/kernel/forge-core/src/alpha.rs".into()],
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}
