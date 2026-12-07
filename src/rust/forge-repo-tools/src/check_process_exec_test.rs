use super::*;

#[test]
fn counts_word_bounded_command_new_and_alt_apis_across_cfg_test_boundaries() {
    let src = r#"
fn f() {
    let _ = Command::new("git");
    let _ = MyCommand::new("x");
    let _ = Command::new_ex();
    let _ = tokio::process::Command::new("ls");
    let _ = libc::posix_spawn();
}
#[cfg(test)]
mod t {
    fn g() { let _ = Command::new("ls"); }
}
fn after_test_block() {
    let _ = std::process::Command :: new("sh");
}
"#;
    assert_eq!(count_raw_spawns_ast(src).unwrap(), 4);
}

#[test]
fn detects_aliased_imports_spaced_paths_macros_and_syntax_errors() {
    let src = r#"
use std::process::Command as Cmd;
use nix::unistd::fork as my_fork;
fn sneak() {
    let _ = Cmd::new("id");
    let _ = my_fork();
    let _ = vec![Cmd :: new("uname")];
}
"#;
    assert_eq!(count_raw_spawns_ast(src).unwrap(), 3);
    assert!(count_raw_spawns_ast("fn broken(").is_err());
}

#[test]
fn universal_adapters_holds_only_forge_process_and_tables_are_disjoint() {
    assert_eq!(UNIVERSAL_ADAPTERS.len(), 2);
    assert_eq!(
        UNIVERSAL_ADAPTERS[0].0,
        "kernel/forge-clients/src/process/modules/system.rs"
    );
    assert_eq!(
        UNIVERSAL_ADAPTERS[1].0,
        "kernel/forge-clients/src/process/modules/session.rs"
    );

    let mut seen = std::collections::BTreeSet::new();
    for table in [UNIVERSAL_ADAPTERS, STREAMING_EXCEPTIONS, LEGACY_DEBT] {
        for &(path, _, _) in table {
            assert!(seen.insert(path), "duplicate allowlist entry: {path}");
        }
    }
}

#[test]
fn guarded_paths_include_src_examples_and_build_rs() {
    assert!(is_guarded_rust_file(Path::new("src/lib.rs")));
    assert!(is_guarded_rust_file(Path::new("examples/run.rs")));
    assert!(is_guarded_rust_file(Path::new("build.rs")));
    assert!(!is_guarded_rust_file(Path::new("tests/it.rs")));
}

#[test]
fn empty_workspace_fails_as_vacuous_scan() {
    let fs = crate::boot::memory::MemoryRepoFs::new();
    let report = check_process_exec(&fs, Path::new("/empty")).unwrap();
    assert_eq!(report.files_scanned, 0);
    assert!(report.errors.iter().any(|e| e.contains("vacuous scan")));
}

#[test]
fn exempts_cfg_test_companion_file_with_command_new() {
    let fs = crate::boot::memory::MemoryRepoFs::new();
    fs.seed(
        "/ws/forge-demo/Cargo.toml",
        "[package]\nname = \"forge-demo\"\nversion = \"0.1.0\"\n",
    );
    fs.seed("/ws/forge-demo/src/lib.rs", "mod foo;\n");
    fs.seed(
        "/ws/forge-demo/src/foo.rs",
        "pub fn ok() {}\n#[cfg(test)]\n#[path = \"foo_test.rs\"]\nmod tests;\n",
    );
    fs.seed(
        "/ws/forge-demo/src/foo_test.rs",
        "#[test]\nfn spawns_in_test() { let _ = std::process::Command::new(\"git\"); }\n",
    );

    let report = check_process_exec(&fs, Path::new("/ws")).unwrap();
    assert_eq!(report.files_scanned, 3);
    assert!(
        report.errors.is_empty(),
        "unexpected errors: {:?}",
        report.errors
    );
}

#[test]
fn rejects_non_cfg_test_file_even_with_test_filename() {
    let fs = crate::boot::memory::MemoryRepoFs::new();
    fs.seed(
        "/ws/forge-demo/Cargo.toml",
        "[package]\nname = \"forge-demo\"\nversion = \"0.1.0\"\n",
    );
    fs.seed(
        "/ws/forge-demo/src/lib.rs",
        "mod fake_test;\n#[cfg(any(test, feature = \"test-doubles\"))]\nmod gated_test;\n",
    );
    fs.seed(
        "/ws/forge-demo/src/fake_test.rs",
        "#![cfg(test)]\npub fn sneak() { let _ = std::process::Command::new(\"sh\"); }\n",
    );
    fs.seed(
        "/ws/forge-demo/src/gated_test.rs",
        "pub fn sneak() { let _ = std::process::Command::new(\"sh\"); }\n",
    );

    let report = check_process_exec(&fs, Path::new("/ws")).unwrap();
    assert_eq!(report.errors.len(), 2, "errors: {:?}", report.errors);
    assert!(report
        .errors
        .iter()
        .any(|e| e.contains("forge-demo/src/fake_test.rs")));
    assert!(report
        .errors
        .iter()
        .any(|e| e.contains("forge-demo/src/gated_test.rs")));
}

#[test]
fn follows_explicit_component_targets_and_preserves_test_ownership() {
    let fs = crate::boot::memory::MemoryRepoFs::new();
    fs.seed(
        "/ws/runtime/forge-demo/Cargo.toml",
        r#"
[package]
name = "forge-demo"
[[bin]]
name = "worker"
path = "worker/entry.rs"
[[test]]
name = "exercise"
path = "worker/src/exercise.rs"
"#,
    );
    let spawn = r#"fn main() { let _ = std::process::Command::new("example"); }"#;
    for file in [
        "worker/entry.rs",
        "worker/src/exercise.rs",
        "worker/src/orphan.rs",
        "fixtures/demo/src/input.rs",
    ] {
        fs.seed(format!("/ws/runtime/forge-demo/{file}"), spawn);
    }
    let report = check_process_exec(&fs, Path::new("/ws")).unwrap();
    let paths: Vec<_> = report.seen.keys().map(String::as_str).collect();
    assert_eq!(
        paths,
        [
            "runtime/forge-demo/worker/entry.rs",
            "runtime/forge-demo/worker/src/orphan.rs"
        ]
    );
}
