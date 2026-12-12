# Q25a Results — Orchestrator Readiness Timeout + First-Cutover Rollback Guard (Seam 1)

- **Base revision:** `6f36bfa1a5da78206ef744ac8862c71678fc41d8` (`origin/main`)
- **Branch:** `feature/agy`
- **Commit:** `daaf0351f656e266c7d90298f4ed5ef8434413f1` (`Q25a: parameterize orchestrator readiness timeout and guard first-cutover rollback`)
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`
- **Build output cleanup:** Deleted `/tmp/target-agy-q25a-orch-guard`; verified `/workspace/homelab/target`, `src/rust/infrastructure/target`, and `src/rust/authoring/target` are absent; preserved `CARGO_HOME` (`/workspace/coverage/cargo`).

## Files Changed (Strict 3-File Fence)

1. **`src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator.rs`** (`727` lines)
   - Updated `RELEASE_RESTART_BOUND` from `1s` to the production default of `120s` (`Duration::from_secs(120)`), added `ORCHESTRATOR_READY_TIMEOUT_ENV = "FORGE_ORCHESTRATOR_READY_TIMEOUT_SECS"`, and added pure parser `parse_readiness_bound(raw: Option<&str>) -> Duration` (falls back to `120s` when unset, empty, zero, or unparsable; parses positive integer seconds `N` to `Duration::from_secs(N)` without reading environment variables in library logic).
   - Stored `readiness_bound: Duration` on `ReleaseOrchestrator`, defaulted `ReleaseOrchestrator::new(...)` to `RELEASE_RESTART_BOUND` (`120s`), added `ReleaseOrchestrator::with_readiness_bound(...)` and `readiness_bound()`, and passed `self.readiness_bound` in `DeployRequest::WatchReadiness`.
   - Added `PointerResponse::NoPrevious` and guarded `ReleaseOrchestrator::rollback()`:
     - When `request.from_version.is_none()`, skips `PointerRequest::RevertLatestToPrevious` completely, skips secondary `restart`/`watch`, emits exactly one `FORGE_DEFECTS` record with `reverted: false` and `previous_version: null`, clears `pending`, and returns `Ok(OrchestratorOutcome { settlement: Settlement::RolledBack { previous_version: None }, .. })` so the binary acks the JetStream delivery.
     - When `request.from_version.is_some()` and `/owned/<role>/previous` is absent, `FsOwnedPointer` checks `IsSymlink` + `Exists` (and handles `FsError::NotFound` on `ReadLink` so both `SystemFsClient` and `MemoryFsClient` succeed cleanly), leaves `/owned/<role>/latest` untouched, returns `Ok(PointerResponse::NoPrevious)`, and `rollback()` settles with `reverted: false`, one defect record, and `Ok(...)`.
     - Preserved existing happy-path rollback when `from_version.is_some()` and `/owned/<role>/previous` exists (`revert`, `restart`, `watch`, one defect record with `reverted: true`).
2. **`src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs`** (`356` lines)
   - Read `FORGE_ORCHESTRATOR_READY_TIMEOUT_SECS` once in `orchestrator_bin::run()`, parsed it via `parse_readiness_bound(...)`, and injected it into `ReleaseOrchestrator::with_readiness_bound(...)`.
3. **`src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator_tests.rs`** (`733` lines)
   - Kept unit-test harness fixtures explicitly on `TEST_RESTART_BOUND = Duration::from_secs(1)` via `ReleaseOrchestrator::with_readiness_bound`.
   - Added tests covering:
     - `default_readiness_bound_is_120_seconds`
     - `readiness_bound_config_parses_override_and_defaults_invalid_values_to_120s`
     - `first_cutover_rollback_without_from_version_skips_revert_and_records_unreverted_defect`
     - `rollback_with_from_version_some_and_missing_previous_pointer_completes_ok_without_revert`
     - `system_fs_pointer_returns_no_previous_without_mutating_latest_when_previous_is_absent`
   - Preserved existing happy-path rollback tests unchanged (`startup_failure_reverts_latest_and_files_one_release_defect`, `filesystem_pointer_rewrites_latest_onto_previous_and_prunes`).

## Verification Record

### 1. Fail-First Proof (New Tests Against Unmodified `orchestrator.rs` at `6f36bfa1a`)
- Command:
  `CARGO_TARGET_DIR=/tmp/target-agy-q25a-orch-guard cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --lib runtime_release::orchestrator::tests -- --nocapture`
- Exit code: `101`
- Counts: `7 passed; 3 failed; 0 ignored`
- Failing tests:
  - `runtime_release::orchestrator::tests::default_readiness_bound_is_120_seconds` -> panicked: `assertion left == right failed: left: [1s], right: [120s]`
  - `runtime_release::orchestrator::tests::first_cutover_rollback_without_from_version_skips_revert_and_records_unreverted_defect` -> panicked: `called Result::unwrap() on an Err value: Io("fs path not found: /owned/pg-proxy/previous")`
  - `runtime_release::orchestrator::tests::rollback_with_from_version_some_and_missing_previous_pointer_completes_ok_without_revert` -> panicked: `called Result::unwrap() on an Err value: Io("fs path not found: /owned/pg-proxy/previous")`

### 2. Post-Fix Verification (`daaf0351f`)
- Focused orchestrator unit tests:
  - Command: `CARGO_TARGET_DIR=/tmp/target-agy-q25a-orch-guard cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --lib runtime_release::orchestrator::tests`
  - Exit code: `0` (`12 passed; 0 failed; 0 ignored`)
- Binary target check:
  - Command: `CARGO_TARGET_DIR=/tmp/target-agy-q25a-orch-guard cargo check --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --bin forge-release-orchestrator --all-targets`
  - Exit code: `0`
- Formatting & Clippy on touched files:
  - Command: `rustfmt --check src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator.rs src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator_tests.rs src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs`
  - Exit code: `0`
  - Command: `CARGO_TARGET_DIR=/tmp/target-agy-q25a-orch-guard cargo clippy --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --lib --bin forge-release-orchestrator --tests`
  - Exit code: `0` (0 warnings in the 3 touched orchestrator files)
- Full `forge-k8s` suite (infrastructure workspace):
  - Command: `CARGO_TARGET_DIR=/tmp/target-agy-q25a-orch-guard cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --no-fail-fast`
  - Exit code: `101` (**43 targets run, 195 passed, 1 failed, 21 ignored**)
  - Sole failure (permitted pre-existing failure on unmodified `6f36bfa1a`): `runner_release_credentials_contract::setup_runner_mints_disjoint_release_tokens_and_units_load_them` (`setup-runner.sh does not mint mac-node-artifact-fetch.token`).
  - All other 42 test targets (`195/195` executed tests, including `forge-k8s` lib unit tests `95 passed; 0 failed`) passed.
- Downstream `forge-scene` BDD compatibility check (authoring workspace, unmodified):
  - Command: `CARGO_TARGET_DIR=/tmp/target-agy-q25a-orch-guard cargo test --manifest-path src/rust/authoring/Cargo.toml -p forge-scene --test bdd_release_pvc_distribution`
  - Exit code: `0` (`4 passed; 0 failed; 0 ignored`, including `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`)

Verdict: PASS
