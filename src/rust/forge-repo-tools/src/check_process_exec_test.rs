use super::*;

#[test]
fn counts_word_bounded_command_new_and_alt_apis_before_cfg_test() {
    let src = "fn f() { Command::new(\"git\"); MyCommand::new(\"x\"); Command::new_ex(); tokio::process::Command::new(\"ls\"); libc::posix_spawn(); }\n#[cfg(test)]\nmod t { fn g() { Command::new(\"ls\"); } }";
    assert_eq!(count_raw_spawns(production_slice(src)), 3);
}

#[test]
fn universal_adapters_holds_only_forge_process_and_tables_are_disjoint() {
    assert_eq!(UNIVERSAL_ADAPTERS.len(), 1);
    assert_eq!(
        UNIVERSAL_ADAPTERS[0].0,
        "forge-clients/src/process/modules/system.rs"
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
    assert!(is_guarded_rust_file("forge-demo/src/lib.rs"));
    assert!(is_guarded_rust_file("forge-demo/examples/run.rs"));
    assert!(is_guarded_rust_file("forge-demo/build.rs"));
    assert!(!is_guarded_rust_file("forge-demo/tests/it.rs"));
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
