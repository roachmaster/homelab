//! Layer 3 voice-checked BDD scenarios for `forge_repo_tools::target_reaper`.

use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::boot::memory::{MemoryRepoFs, MemoryRepoProcess};
use forge_repo_tools::{
    register_repo_tools_with, MemoryTargetReapFs, ReapMode, ReapTier, RepoToolsConfig,
    SkippedTargetReason, TargetReapConfig, TargetReapReport, CACHEDIR_TAG_SIGNATURE,
};
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::PathBuf;

const FEATURE: &str = include_str!("../features/cargo_target_reaper.feature");

fn cargo_tag_bytes() -> Vec<u8> {
    format!(
        "{CACHEDIR_TAG_SIGNATURE}\n# Created by cargo for Forge BDD target reaper verification.\n"
    )
    .into_bytes()
}

#[derive(Default)]
struct ReaperWorld {
    fs: MemoryTargetReapFs,
    config: TargetReapConfig,
    report: Option<TargetReapReport>,
}

impl ReaperWorld {
    fn run_through_registered_service(&mut self) -> Result<(), String> {
        let repo_cfg = RepoToolsConfig::for_repo_root("/workspace/homelab");
        let group = register_repo_tools_with(
            repo_cfg,
            MemoryRepoFs::default(),
            MemoryRepoProcess::default(),
        )
        .map_err(|e| e.to_string())?;
        let frozen = Registry::new()
            .register(group)
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?;
        let ((), factories) = frozen.into_factories();
        let singleton = factories
            .service
            .into_singleton()
            .map_err(|e| e.to_string())?;
        let svc = singleton.acquire().map_err(|e| e.to_string())?;
        let report = svc
            .reap_cargo_targets_with(&self.fs, &self.config)
            .map_err(|e| e.to_string())?;
        self.report = Some(report);
        Ok(())
    }
}

fn steps() -> Steps<ReaperWorld> {
    Steps::new()
        .given(
            "a persistent workspace volume can accumulate redundant peer targets and stale coverage directories",
            |w: &mut ReaperWorld, _| {
                w.fs = MemoryTargetReapFs::with_now_secs(100_000);
                let tag = cargo_tag_bytes();
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/CACHEDIR.TAG",
                    tag.clone(),
                    80_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/deps/libforge_core-1111111111111111.rlib",
                    vec![b'C'; 4_096],
                    95_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/authoring/target/CACHEDIR.TAG",
                    tag.clone(),
                    70_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/authoring/target/debug/deps/libforge_agent-2222222222222222.rlib",
                    vec![b'A'; 8_192],
                    70_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/coverage/forge-codex-coverage-baseline-01-llvm-target/CACHEDIR.TAG",
                    tag,
                    60_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/coverage/forge-codex-coverage-baseline-01-llvm-target/debug/deps/instrumented.o",
                    vec![b'I'; 16_384],
                    60_000,
                    false,
                );

                let mut cfg =
                    TargetReapConfig::for_scan_root("/workspace/homelab/src/rust", ReapMode::Enforce);
                cfg.scan_roots.push(PathBuf::from("/workspace/coverage"));
                cfg.canonical_target = Some(PathBuf::from("/workspace/homelab/src/rust/target"));
                cfg.active_grace_secs = 900;
                w.config = cfg;
                Ok(())
            },
        )
        .when(
            "the target reaper enforces cleanup with a canonical shared target",
            |w: &mut ReaperWorld, _| w.run_through_registered_service(),
        )
        .then(
            "redundant peer targets and stale coverage directories disappear while the canonical cache remains intact",
            |w: &mut ReaperWorld, _| {
                let Some(report) = w.report.as_ref() else {
                    return ensure(false, "reaper report missing");
                };
                ensure(
                    !w.fs.exists("/workspace/homelab/src/rust/authoring/target")
                        && !w.fs.exists(
                            "/workspace/coverage/forge-codex-coverage-baseline-01-llvm-target"
                        )
                        && w.fs.exists(
                            "/workspace/homelab/src/rust/target/debug/deps/libforge_core-1111111111111111.rlib"
                        )
                        && report
                            .actions
                            .iter()
                            .any(|a| a.tier == ReapTier::RedundantTargetDir)
                        && report
                            .actions
                            .iter()
                            .any(|a| a.tier == ReapTier::CoverageScratch),
                    "expected redundant peer target and coverage scratch directories to be reaped while canonical target survived",
                )
            },
        )
        .given(
            "a Rust checkout may contain a tracked target source module alongside an active build",
            |w: &mut ReaperWorld, _| {
                w.fs = MemoryTargetReapFs::with_now_secs(100_000);
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/ide/forge-remote/src/target/mod.rs",
                    b"pub struct RemoteTarget;\n".to_vec(),
                    99_990,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/CACHEDIR.TAG",
                    cargo_tag_bytes(),
                    99_950,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/deps/active_test-0123456789abcdef",
                    vec![b'T'; 32_768],
                    99_950,
                    true,
                );

                let mut cfg =
                    TargetReapConfig::for_scan_root("/workspace/homelab/src/rust", ReapMode::Enforce);
                cfg.canonical_target = Some(PathBuf::from("/workspace/homelab/src/rust/target"));
                cfg.active_grace_secs = 900;
                cfg.test_bin_ttl_secs = 0;
                w.config = cfg;
                Ok(())
            },
        )
        .when(
            "the target reaper scans the checkout during active compilation",
            |w: &mut ReaperWorld, _| w.run_through_registered_service(),
        )
        .then(
            "both the source module and the active build tree stay untouched with recorded skip reasons",
            |w: &mut ReaperWorld, _| {
                let Some(report) = w.report.as_ref() else {
                    return ensure(false, "reaper report missing");
                };
                let saw_source_skip = report.skipped.iter().any(|s| {
                    s.path == PathBuf::from("/workspace/homelab/src/rust/ide/forge-remote/src/target")
                        && s.reason == SkippedTargetReason::SourceModuleDirectory
                });
                let saw_active_skip = report.skipped.iter().any(|s| {
                    s.path == PathBuf::from("/workspace/homelab/src/rust/target")
                        && s.reason == SkippedTargetReason::ActiveBuildWithinGrace
                });
                ensure(
                    report.bytes_reclaimed == 0
                        && saw_source_skip
                        && saw_active_skip
                        && w.fs.exists("/workspace/homelab/src/rust/ide/forge-remote/src/target/mod.rs")
                        && w.fs.exists(
                            "/workspace/homelab/src/rust/target/debug/deps/active_test-0123456789abcdef"
                        ),
                    "expected tracked source module and active target build tree to be fenced untouched",
                )
            },
        )
        .given(
            "a shared target cache needs periodic pruning of linked test binaries and incremental sessions",
            |w: &mut ReaperWorld, _| {
                w.fs = MemoryTargetReapFs::with_now_secs(100_000);
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/CACHEDIR.TAG",
                    cargo_tag_bytes(),
                    50_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/deps/bdd_runner-abcdef0123456789",
                    vec![b'X'; 30_000],
                    80_000,
                    true,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/incremental/forge_scene-123/s-abc/dep-graph.bin",
                    vec![b'G'; 12_000],
                    60_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/deps/libforge_scene-abcdef0123456789.rlib",
                    vec![b'R'; 10_000],
                    80_000,
                    false,
                );

                let mut cfg =
                    TargetReapConfig::for_scan_root("/workspace/homelab/src/rust", ReapMode::Enforce);
                cfg.canonical_target = Some(PathBuf::from("/workspace/homelab/src/rust/target"));
                cfg.active_grace_secs = 900;
                cfg.test_bin_ttl_secs = 3_600;
                cfg.incremental_ttl_secs = 21_600;
                cfg.max_age_secs = 259_200;
                w.config = cfg;
                Ok(())
            },
        )
        .when(
            "the target reaper prunes expired test executables and incremental caches",
            |w: &mut ReaperWorld, _| w.run_through_registered_service(),
        )
        .then(
            "fat test executables and incremental directories vanish while compiled library rlibs survive",
            |w: &mut ReaperWorld, _| {
                let Some(report) = w.report.as_ref() else {
                    return ensure(false, "reaper report missing");
                };
                ensure(
                    !w.fs.exists(
                        "/workspace/homelab/src/rust/target/debug/deps/bdd_runner-abcdef0123456789"
                    ) && !w
                        .fs
                        .exists("/workspace/homelab/src/rust/target/debug/incremental")
                        && w.fs.exists(
                            "/workspace/homelab/src/rust/target/debug/deps/libforge_scene-abcdef0123456789.rlib"
                        )
                        && report
                            .actions
                            .iter()
                            .any(|a| a.tier == ReapTier::LinkedTestBinary)
                        && report
                            .actions
                            .iter()
                            .any(|a| a.tier == ReapTier::IncrementalCache),
                    "expected linked test binary and incremental cache to be reaped while rlib survived",
                )
            },
        )
        .given(
            "a quiescent shared target cache can exceed its configured byte ceiling",
            |w: &mut ReaperWorld, _| {
                w.fs = MemoryTargetReapFs::with_now_secs(100_000);
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/CACHEDIR.TAG",
                    cargo_tag_bytes(),
                    50_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/deps/liboldest-1111111111111111.rlib",
                    vec![b'1'; 20_000],
                    90_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/deps/libmiddle-2222222222222222.rlib",
                    vec![b'2'; 20_000],
                    94_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/target/debug/deps/libwarmest-3333333333333333.rlib",
                    vec![b'3'; 15_000],
                    98_000,
                    false,
                );

                let mut cfg =
                    TargetReapConfig::for_scan_root("/workspace/homelab/src/rust", ReapMode::Enforce);
                cfg.canonical_target = Some(PathBuf::from("/workspace/homelab/src/rust/target"));
                cfg.active_grace_secs = 900;
                cfg.max_total_bytes = 40_000;
                cfg.low_water_bytes = 20_000;
                w.config = cfg;
                Ok(())
            },
        )
        .when(
            "the target reaper enforces the high-water byte budget",
            |w: &mut ReaperWorld, _| w.run_through_registered_service(),
        )
        .then(
            "oldest build artifacts evict down to the low-water mark while preserving warm core artifacts",
            |w: &mut ReaperWorld, _| {
                let Some(report) = w.report.as_ref() else {
                    return ensure(false, "reaper report missing");
                };
                ensure(
                    report.within_ceiling
                        && report.bytes_after <= 20_000
                        && !w.fs.exists(
                            "/workspace/homelab/src/rust/target/debug/deps/liboldest-1111111111111111.rlib"
                        )
                        && !w.fs.exists(
                            "/workspace/homelab/src/rust/target/debug/deps/libmiddle-2222222222222222.rlib"
                        )
                        && w.fs.exists(
                            "/workspace/homelab/src/rust/target/debug/deps/libwarmest-3333333333333333.rlib"
                        )
                        && report
                            .actions
                            .iter()
                            .any(|a| a.tier == ReapTier::HighWaterEviction),
                    "expected oldest artifacts to evict down to low-water while warmest core rlib survived",
                )
            },
        )
        .given(
            "an operator may audit reclaimable Cargo cache bytes before enabling enforcement",
            |w: &mut ReaperWorld, _| {
                w.fs = MemoryTargetReapFs::with_now_secs(100_000);
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/kernel/target/CACHEDIR.TAG",
                    cargo_tag_bytes(),
                    70_000,
                    false,
                );
                w.fs.seed_file(
                    "/workspace/homelab/src/rust/kernel/target/debug/deps/libforge_core-9999999999999999.rlib",
                    vec![b'K'; 12_345],
                    70_000,
                    false,
                );

                let mut cfg =
                    TargetReapConfig::for_scan_root("/workspace/homelab/src/rust", ReapMode::DryRun);
                cfg.canonical_target = Some(PathBuf::from("/workspace/homelab/src/rust/target"));
                cfg.active_grace_secs = 900;
                w.config = cfg;
                Ok(())
            },
        )
        .when(
            "the target reaper evaluates the workspace in dry-run mode",
            |w: &mut ReaperWorld, _| w.run_through_registered_service(),
        )
        .then(
            "the report totals every reclaimable byte while leaving all files on disk",
            |w: &mut ReaperWorld, _| {
                let Some(report) = w.report.as_ref() else {
                    return ensure(false, "reaper report missing");
                };
                ensure(
                    report.mode == ReapMode::DryRun
                        && report.bytes_reclaimed > 12_345
                        && w.fs.exists(
                            "/workspace/homelab/src/rust/kernel/target/debug/deps/libforge_core-9999999999999999.rlib"
                        ),
                    "expected dry-run report to compute reclaimable bytes without mutating disk",
                )
            },
        )
}

#[test]
fn cargo_target_reaper_feature() {
    verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("cargo_target_reaper.feature failed:\n{errors}"));
}
