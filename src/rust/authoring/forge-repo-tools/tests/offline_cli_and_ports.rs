//! Offline integration coverage for `forge-repo` CLI subcommands, `SystemRepoFs` port,
//! and static workspace analysis APIs (`check_workspace_imports`, `check_core_layers`,
//! `check_test_summary_file`, `audit_postgres_connections`).

use forge_core::io_client::IoClient;
use forge_repo_tools::{
    audit_postgres_connections, check_core_layers, check_test_summary_file,
    check_workspace_imports, RepoFsRequest, RepoFsResponse, SystemRepoFs,
};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

fn repo_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-repo"));
    cmd.stdin(Stdio::null());
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    cmd
}

#[test]
fn forge_repo_cli_subcommands_cover_parsing_validation_and_static_checks_offline() {
    let tmp = temp_dir("forge-repo-cli");
    let rust_root = tmp.join("src/rust");
    let demo_src = rust_root.join("forge-demo/src");
    let core_src = rust_root.join("kernel/forge-core/src");
    std::fs::create_dir_all(&demo_src).unwrap();
    std::fs::create_dir_all(&core_src).unwrap();
    std::fs::write(
        rust_root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"kernel/forge-core\", \"forge-demo\"]\n",
    )
    .unwrap();
    for (src, name) in [(&core_src, "forge-core"), (&demo_src, "forge-demo")] {
        std::fs::write(
            src.parent().unwrap().join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        )
        .unwrap();
    }
    std::fs::write(
        core_src.join("lib.rs"),
        "pub mod io_client {}\npub fn ok() -> i32 { 1 }\n",
    )
    .unwrap();
    std::fs::write(
        demo_src.join("lib.rs"),
        "use std::collections::BTreeMap;\npub fn m() -> BTreeMap<String, i32> { BTreeMap::new() }\n",
    )
    .unwrap();
    let bad_sum = tmp.join("summary.txt");
    std::fs::write(
        &bad_sum,
        "test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured\n",
    )
    .unwrap();

    // Help + usage errors
    assert!(repo_cmd().arg("--help").output().unwrap().status.success());
    assert!(!repo_cmd().output().unwrap().status.success());
    assert!(!repo_cmd()
        .arg("no-such-cmd")
        .output()
        .unwrap()
        .status
        .success());

    // rust-ast text + json + spans
    let r_ast = repo_cmd()
        .args([
            "rust-ast",
            "--root",
            tmp.to_str().unwrap(),
            "--format",
            "json",
            "--min-lines",
            "1",
            "--max-lines",
            "500",
            "--spans",
            "--all-files",
        ])
        .output()
        .unwrap();
    assert!(r_ast.status.success());

    // check-imports text + json + strict and check-process-exec on fast fixture
    let _ = repo_cmd()
        .args([
            "check-imports",
            "--root",
            tmp.to_str().unwrap(),
            "--strict",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    let r_pe = repo_cmd()
        .args(["check-process-exec", "--root", rust_root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(r_pe.status.success());

    // check-core-layers + audit-postgres-connections + check-test-summary
    let r_layers = repo_cmd()
        .args(["check-core-layers", "--root", tmp.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = r_layers.status;

    let r_pg = repo_cmd()
        .args([
            "audit-postgres-connections",
            "--root",
            tmp.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(r_pg.status.success());

    let r_sum = repo_cmd()
        .args([
            "check-test-summary",
            "--file",
            bad_sum.to_str().unwrap(),
            "--min-passed",
            "2",
            "--max-ignored",
            "0",
        ])
        .output()
        .unwrap();
    assert!(r_sum.status.success());
    let r_sum_fail = repo_cmd()
        .args([
            "check-test-summary",
            "--file",
            bad_sum.to_str().unwrap(),
            "--min-passed",
            "999",
        ])
        .output()
        .unwrap();
    assert!(!r_sum_fail.status.success());

    // pin-check / conflict-scan / pin-refresh / merge-orchestrate / pre-ci-gate / release-procedure / record-takeover validation edges
    let sha1 = "1".repeat(40);
    let sha2 = "2".repeat(40);
    let dig = "a".repeat(64);
    for args in [
        vec!["pin-check", "--help"],
        vec!["check-imports", "--help"],
        vec!["rust-ast", "--help"],
        vec![
            "pin-check",
            "--task-base",
            &sha1,
            "--main-tip",
            &sha2,
            "--workflow-digest",
            &dig,
            "--recipe-digest",
            &dig,
            "--generation",
            "1",
            "--format",
            "json",
        ],
        vec![
            "pin-check",
            "--task-base",
            &sha1,
            "--main-tip",
            &sha1,
            "--workflow-digest",
            &dig,
            "--recipe-digest",
            &dig,
            "--format",
            "text",
        ],
    ] {
        let out = repo_cmd().args(&args).output().unwrap();
        assert!(out.status.success());
    }

    for bad_args in [
        vec!["rust-ast", "--format"],
        vec!["rust-ast", "--format", "xml"],
        vec!["rust-ast", "--min-lines", "nope"],
        vec!["check-imports", "--bogus"],
        vec!["affected"],
        vec!["affected", "build", "--bogus"],
        vec!["affected-plan-check", "only-one"],
        vec!["ast-yaml", "--bad"],
        vec!["cargo"],
        vec!["ui"],
        vec!["ui", "bad"],
        vec!["ui-qa", "extra"],
        vec!["pin-check", "--task-base", &sha1],
        vec![
            "pin-check",
            "--task-base",
            &sha1,
            "--main-tip",
            &sha1,
            "--main-ref",
            "main",
            "--workflow-digest",
            &dig,
            "--recipe-digest",
            &dig,
        ],
        vec!["conflict-scan", "--base", &sha1],
        vec!["conflict-scan", "--generated-rule", "missing_eq"],
        vec!["pin-refresh", "--task-base", &sha1],
        vec!["pin-refresh", "--gate", "missing_eq"],
        vec!["merge-orchestrate", "--base", &sha1],
        vec!["merge-orchestrate", "--ci-signal", "invalid"],
        vec!["pre-ci-gate", "--bogus"],
        vec!["release-procedure"],
        vec!["release-procedure", "--dry-run", "--execute"],
        vec!["record-takeover"],
        vec!["record-takeover", "--checkpoint", "a", "--bogus"],
    ] {
        let out = repo_cmd().args(&bad_args).output().unwrap();
        assert!(!out.status.success(), "expected failure for {bad_args:?}");
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn system_repo_fs_and_static_checkers_exercise_all_variants() {
    let fs = SystemRepoFs;
    let tmp = temp_dir("forge-repo-fs");
    std::fs::create_dir_all(&tmp).unwrap();

    let RepoFsResponse::Path(created) = fs
        .execute(RepoFsRequest::CreateTempDir {
            parent: tmp.clone(),
            prefix: "sub-".into(),
        })
        .unwrap()
    else {
        panic!("expected Path");
    };
    let a = created.join("a/hello.rs");
    fs.execute(RepoFsRequest::WriteBytes {
        path: a.clone(),
        bytes: b"pub fn x() {}\n".to_vec(),
    })
    .unwrap();
    assert_eq!(
        fs.execute(RepoFsRequest::IsFile(a.clone())).unwrap(),
        RepoFsResponse::Bool(true)
    );
    assert_eq!(
        fs.execute(RepoFsRequest::IsDir(created.join("a"))).unwrap(),
        RepoFsResponse::Bool(true)
    );
    assert_eq!(
        fs.execute(RepoFsRequest::IsSymlink(a.clone())).unwrap(),
        RepoFsResponse::Bool(false)
    );
    assert_eq!(
        fs.execute(RepoFsRequest::FileLen(a.clone())).unwrap(),
        RepoFsResponse::Len(14)
    );
    let RepoFsResponse::Bytes(read_back) = fs.execute(RepoFsRequest::ReadBytes(a.clone())).unwrap()
    else {
        panic!("expected Bytes");
    };
    assert_eq!(read_back, b"pub fn x() {}\n");

    let RepoFsResponse::Entries(entries) = fs
        .execute(RepoFsRequest::ListDir(created.join("a")))
        .unwrap()
    else {
        panic!("expected Entries");
    };
    assert_eq!(entries, vec!["hello.rs"]);

    let RepoFsResponse::Paths(walked) = fs
        .execute(RepoFsRequest::WalkFiles {
            root: created.clone(),
            skip_dirs: vec!["target".into()],
        })
        .unwrap()
    else {
        panic!("expected Paths");
    };
    assert_eq!(walked.len(), 1);

    #[cfg(unix)]
    {
        let link = created.join("sym.rs");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        assert_eq!(
            fs.execute(RepoFsRequest::IsSymlink(link.clone())).unwrap(),
            RepoFsResponse::Bool(true)
        );
        assert!(matches!(
            fs.execute(RepoFsRequest::ReadLink(link)).unwrap(),
            RepoFsResponse::Path(_)
        ));
    }

    let copy_dst = tmp.join("copied");
    fs.execute(RepoFsRequest::CopyTreeFollowRoot {
        from: created.clone(),
        to: copy_dst.clone(),
        skip_names: vec![],
    })
    .unwrap();
    assert!(copy_dst.join("a/hello.rs").is_file());
    let _ = fs
        .execute(RepoFsRequest::FindExecutable("cargo".into()))
        .unwrap();

    // Also run direct static checks on tmp workspace
    let ws = tmp.join("ws");
    std::fs::create_dir_all(ws.join("src/rust/kernel/forge-core/src")).unwrap();
    std::fs::write(
        ws.join("src/rust/Cargo.toml"),
        "[workspace]\nmembers = [\"kernel/forge-core\"]\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/rust/kernel/forge-core/src/lib.rs"),
        "pub fn ok() {}\n",
    )
    .unwrap();
    let _ = check_workspace_imports(&fs, &ws);
    let _ = check_core_layers(&fs, &ws.join("src/rust/kernel/forge-core"));
    let _ = audit_postgres_connections(&fs, &ws);
    let sum_file = tmp.join("sum.txt");
    std::fs::write(
        &sum_file,
        "test result: ok. 3 passed; 0 failed; 0 ignored\n",
    )
    .unwrap();
    assert!(check_test_summary_file(&fs, &sum_file, 1, 0).is_ok());

    let _ = std::fs::remove_dir_all(&tmp);
}
