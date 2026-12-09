//! Unit and filesystem-adapter tests for `forge_repo_tools::target_reaper`.

use super::*;
use std::path::{Path, PathBuf};

const TAG_BYTES: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55\n# Created by cargo.\n";

#[test]
fn classifiers_distinguish_linked_test_binaries_from_libraries_and_source_modules() {
    assert!(is_authentic_cargo_target_header(TAG_BYTES));
    assert!(!is_authentic_cargo_target_header(b"not a cachedir tag"));

    assert!(is_hashed_linked_test_binary(
        "forge_k8s-0123456789abcdef",
        true
    ));
    assert!(is_hashed_linked_test_binary(
        "bdd_cargo_target_reaper-abcdef0123456789",
        true
    ));
    // Non-executable or wrong hash length/case rejected.
    assert!(!is_hashed_linked_test_binary(
        "forge_k8s-0123456789abcdef",
        false
    ));
    assert!(!is_hashed_linked_test_binary("forge_k8s-012345", true));
    assert!(!is_hashed_linked_test_binary(
        "forge_k8s-0123456789ABCDEF",
        true
    ));
    // Libraries, metadata, dep-info, and proc-macro shared objects preserved.
    for keep in [
        "libforge_core-0123456789abcdef.rlib",
        "libforge_core-0123456789abcdef.rmeta",
        "libforge_macros-0123456789abcdef.so",
        "libforge_macros-0123456789abcdef.dylib",
        "forge_k8s-0123456789abcdef.d",
    ] {
        assert!(
            !is_hashed_linked_test_binary(keep, true),
            "must never classify {keep} as a disposable test executable"
        );
    }
}

#[test]
fn config_validation_rejects_relative_parent_and_inverted_watermarks() {
    assert!(TargetReapConfig::default().validate().is_err());
    assert!(
        TargetReapConfig::for_scan_root("relative/path", ReapMode::DryRun)
            .validate()
            .is_err()
    );
    assert!(
        TargetReapConfig::for_scan_root("/workspace/../escape", ReapMode::DryRun)
            .validate()
            .is_err()
    );
    let mut inverted = TargetReapConfig::for_scan_root("/workspace/src/rust", ReapMode::Enforce);
    inverted.max_total_bytes = 100;
    inverted.low_water_bytes = 200;
    assert!(inverted.validate().is_err());
}

#[test]
fn protects_tracked_source_target_module_symlinks_and_active_builds() {
    let now = 100_000u64;
    let fs = MemoryTargetReapFs::with_now_secs(now);

    // 1. Tracked source module `ide/forge-remote/src/target/mod.rs` must never be touched.
    fs.seed_file(
        "/repo/src/rust/ide/forge-remote/src/target/mod.rs",
        b"pub struct TargetId;\n",
        10_000,
        false,
    );
    // 2. Unverified directory named `target` without CACHEDIR.TAG.
    fs.seed_file(
        "/repo/src/rust/custom/target/notes.txt",
        b"manual artifact",
        10_000,
        false,
    );
    // 3. Symlinked target directory.
    fs.seed_symlink("/repo/src/rust/ui/target", 10_000);
    // 4. Active target modified 120s ago (within 900s grace window).
    fs.seed_file(
        "/repo/src/rust/target/CACHEDIR.TAG",
        TAG_BYTES,
        90_000,
        false,
    );
    fs.seed_sized_file(
        "/repo/src/rust/target/debug/deps/forge_ci-0123456789abcdef",
        b"\x7fELF",
        80 * 1024 * 1024,
        now - 120,
        true,
    );

    let mut cfg = TargetReapConfig::for_scan_root("/repo/src/rust", ReapMode::Enforce);
    cfg.canonical_target = Some(PathBuf::from("/repo/src/rust/target"));
    cfg.active_grace_secs = 900;
    cfg.test_bin_ttl_secs = 0;

    let report = reap_cargo_targets(&fs, &cfg).unwrap();
    assert_eq!(report.bytes_reclaimed, 0);
    assert_eq!(report.actions.len(), 0);
    assert!(fs.exists("/repo/src/rust/ide/forge-remote/src/target/mod.rs"));
    assert!(fs.exists("/repo/src/rust/custom/target/notes.txt"));
    assert!(fs.exists("/repo/src/rust/target/debug/deps/forge_ci-0123456789abcdef"));
    assert!(report
        .skipped
        .iter()
        .any(|s| s.reason == SkippedTargetReason::SourceModuleDirectory));
    assert!(report
        .skipped
        .iter()
        .any(|s| s.reason == SkippedTargetReason::MissingCargoSignature));
    assert!(report
        .skipped
        .iter()
        .any(|s| s.reason == SkippedTargetReason::SymlinkRejected));
    assert!(report
        .skipped
        .iter()
        .any(|s| s.reason == SkippedTargetReason::ActiveBuildWithinGrace));
}

#[test]
fn dry_run_and_enforce_reap_four_tiers_and_enforce_low_water_ceiling() {
    let now = 500_000u64;
    let fs = MemoryTargetReapFs::with_now_secs(now);

    // Tier 1A: Orphan coverage scratch tree (20 MiB)
    fs.seed_file(
        "/repo/coverage/run-01-llvm-target/CACHEDIR.TAG",
        TAG_BYTES,
        now - 5_000,
        false,
    );
    fs.seed_sized_file(
        "/repo/coverage/run-01-llvm-target/debug/deps/cov.o",
        b"obj",
        20 * 1024 * 1024,
        now - 5_000,
        false,
    );

    // Tier 1B: Redundant peer workspace target `src/rust/kernel/target` (30 MiB)
    fs.seed_file(
        "/repo/src/rust/kernel/target/CACHEDIR.TAG",
        TAG_BYTES,
        now - 4_000,
        false,
    );
    fs.seed_sized_file(
        "/repo/src/rust/kernel/target/debug/deps/libforge_core-1111111111111111.rlib",
        b"rlib",
        30 * 1024 * 1024,
        now - 4_000,
        false,
    );

    // Canonical shared target `/repo/src/rust/target`:
    fs.seed_file(
        "/repo/src/rust/target/CACHEDIR.TAG",
        TAG_BYTES,
        now - 50_000,
        false,
    );
    // Tier 2A: Fat linked test binary + companion `.d` (50 MiB + 4 KiB)
    fs.seed_sized_file(
        "/repo/src/rust/target/debug/deps/forge_k8s-0123456789abcdef",
        b"\x7fELF",
        50 * 1024 * 1024,
        now - 7_200,
        true,
    );
    fs.seed_sized_file(
        "/repo/src/rust/target/debug/deps/forge_k8s-0123456789abcdef.d",
        b"deps",
        4 * 1024,
        now - 7_200,
        false,
    );
    // Tier 2B: Stale incremental cache (15 MiB)
    fs.seed_sized_file(
        "/repo/src/rust/target/debug/incremental/forge_k8s-xyz/s-1/work.bin",
        b"inc",
        15 * 1024 * 1024,
        now - 30_000,
        false,
    );
    // Warm `.rlib` libraries: one older (25 MiB) and one fresher (18 MiB) + proc-macro `.so` (2 MiB)
    fs.seed_sized_file(
        "/repo/src/rust/target/debug/deps/libold_dep-2222222222222222.rlib",
        b"rlib",
        25 * 1024 * 1024,
        now - 9_000,
        false,
    );
    fs.seed_sized_file(
        "/repo/src/rust/target/debug/deps/libwarm_core-3333333333333333.rlib",
        b"rlib",
        18 * 1024 * 1024,
        now - 2_000,
        false,
    );
    fs.seed_sized_file(
        "/repo/src/rust/target/debug/deps/libforge_macros-4444444444444444.so",
        b"so",
        2 * 1024 * 1024,
        now - 1_500,
        true,
    );

    let mut dry_cfg = TargetReapConfig {
        scan_roots: vec![
            PathBuf::from("/repo/src/rust"),
            PathBuf::from("/repo/coverage"),
        ],
        canonical_target: Some(PathBuf::from("/repo/src/rust/target")),
        max_total_bytes: 30 * 1024 * 1024, // 30 MiB ceiling forces Tier 4 eviction of older 25 MiB rlib
        low_water_bytes: 22 * 1024 * 1024, // 22 MiB low-water preserves warm 18 MiB rlib + 2 MiB .so
        active_grace_secs: 900,
        test_bin_ttl_secs: 3_600,
        incremental_ttl_secs: 21_600,
        max_age_secs: 259_200,
        reap_redundant_targets: true,
        mode: ReapMode::DryRun,
    };

    let dry = reap_cargo_targets(&fs, &dry_cfg).unwrap();
    assert!(dry.within_ceiling);
    // DryRun performs zero mutations.
    assert!(fs.exists("/repo/src/rust/kernel/target/CACHEDIR.TAG"));
    assert!(fs.exists("/repo/src/rust/target/debug/deps/forge_k8s-0123456789abcdef"));

    dry_cfg.mode = ReapMode::Enforce;
    let enforced = reap_cargo_targets(&fs, &dry_cfg).unwrap();
    assert_eq!(enforced.bytes_reclaimed, dry.bytes_reclaimed);
    assert_eq!(enforced.bytes_after, dry.bytes_after);
    assert!(enforced.within_ceiling);

    // Removed across Tiers 1, 2, and 4:
    assert!(!fs.exists("/repo/coverage/run-01-llvm-target"));
    assert!(!fs.exists("/repo/src/rust/kernel/target"));
    assert!(!fs.exists("/repo/src/rust/target/debug/deps/forge_k8s-0123456789abcdef"));
    assert!(!fs.exists("/repo/src/rust/target/debug/deps/forge_k8s-0123456789abcdef.d"));
    assert!(!fs.exists("/repo/src/rust/target/debug/incremental"));
    assert!(!fs.exists("/repo/src/rust/target/debug/deps/libold_dep-2222222222222222.rlib"));

    // Preserved warm cache below low-water mark:
    assert!(fs.exists("/repo/src/rust/target/CACHEDIR.TAG"));
    assert!(fs.exists("/repo/src/rust/target/debug/deps/libwarm_core-3333333333333333.rlib"));
    assert!(fs.exists("/repo/src/rust/target/debug/deps/libforge_macros-4444444444444444.so"));

    // Second pass is idempotent.
    let second = reap_cargo_targets(&fs, &dry_cfg).unwrap();
    assert_eq!(second.bytes_reclaimed, 0);
    assert!(second.within_ceiling);
}

#[test]
fn system_target_reap_fs_executes_against_real_tempdir_fixture() {
    let dir = std::env::temp_dir().join(format!("forge-reaper-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let deps = dir.join("target/debug/deps");
    std::fs::create_dir_all(&deps).unwrap();
    std::fs::write(dir.join("target/CACHEDIR.TAG"), TAG_BYTES).unwrap();
    let test_bin = deps.join("forge_demo-0123456789abcdef");
    std::fs::write(&test_bin, vec![b'X'; 4096]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&test_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let keep_rlib = deps.join("libforge_demo-0123456789abcdef.rlib");
    std::fs::write(&keep_rlib, vec![b'R'; 2048]).unwrap();

    let mut cfg = TargetReapConfig::for_scan_root(&dir, ReapMode::Enforce);
    cfg.canonical_target = Some(dir.join("target"));
    cfg.active_grace_secs = 0;
    cfg.test_bin_ttl_secs = 0;

    let report = reap_cargo_targets(&SystemTargetReapFs, &cfg).unwrap();
    assert_eq!(report.files_removed, 1);
    assert!(!Path::new(&test_bin).exists());
    assert!(Path::new(&keep_rlib).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reaps_legacy_nested_per_owner_coverage_targets_without_double_counting_unified_target() {
    let fs = MemoryTargetReapFs::with_now_secs(100_000);
    fs.seed_file(
        "/workspace/coverage/target/CACHEDIR.TAG",
        TAG_BYTES,
        80_000,
        false,
    );
    fs.seed_file(
        "/workspace/coverage/target/debug/deps/libshared-1111111111111111.rlib",
        vec![b'S'; 4_096],
        90_000,
        false,
    );
    fs.seed_file(
        "/workspace/coverage/target/authoring/CACHEDIR.TAG",
        TAG_BYTES,
        70_000,
        false,
    );
    fs.seed_file(
        "/workspace/coverage/target/authoring/debug/deps/libold-2222222222222222.rlib",
        vec![b'O'; 8_192],
        70_000,
        false,
    );

    let mut cfg = TargetReapConfig::for_scan_root("/workspace/coverage", ReapMode::Enforce);
    cfg.canonical_target = Some(PathBuf::from("/workspace/coverage/target"));
    cfg.active_grace_secs = 900;

    let report = reap_cargo_targets(&fs, &cfg).unwrap();
    assert_eq!(report.targets_discovered, 2);
    assert!(!fs.exists("/workspace/coverage/target/authoring"));
    assert!(fs.exists("/workspace/coverage/target/debug/deps/libshared-1111111111111111.rlib"));
    assert!(report.actions.iter().any(|a| a.path
        == Path::new("/workspace/coverage/target/authoring")
        && a.tier == ReapTier::RedundantTargetDir));
}
