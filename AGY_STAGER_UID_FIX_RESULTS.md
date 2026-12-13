# Trap-2 Continuation (GID 10082 Alignment & Boot-Time Repair) — Results

- **Base revision (`origin/main`):** `e77254a678d8baf8c80aec906b6b6b3f5457b90d`
- **Trap-2 commit 1 (preserved base on `feature/agy`):** `0234ec82b5660c31faca2638a1a896757eda8b84` (rebased copy of `a85c126535a59f4d1e68770c194b7d7129c4da0e`)
- **Trap-2 continuation commit (`HEAD` on `feature/agy`):** `602c9648838cc10fc27a665ad3c87ecfa991df0c`
- **Pod / Hostname:** `forge-agy-trap2-continuation-04-t8rrg` (`uid=1000 gid=1000 groups=1000`)
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`
- **Publication state:** Committed locally on `feature/agy` (`0234ec82b` + `602c96488`); not pushed.
- **Fence compliance (`git diff origin/main --name-only`):**
  - `src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml` (from `0234ec82b`)
  - `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager.rs` (`0234ec82b` + `602c96488`)
  - `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager_tests.rs` (`0234ec82b` + `602c96488`)
  - `src/rust/infrastructure/forge-k8s/tests/owned_pvc_stager_chart.rs` (from `0234ec82b`)
- **Continuation commit diff (`git diff 0234ec82b..602c96488 --name-only`):**
  - `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager.rs`
  - `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager_tests.rs`

---

## Summary of Implementation

### 1. GID 10082 Alignment (Fail-Closed, Injectable Target GID)
- Added `pub const ORCHESTRATOR_OWNED_GID: u32 = 10082;` in `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager.rs:26`.
- Added `owned_dir_gid: u32` to `OwnedPvcStager<F>`, defaulting to `ORCHESTRATOR_OWNED_GID` (`10082`) in `OwnedPvcStager::new` (`stager.rs:386`), with builder `OwnedPvcStager::with_owned_dir_gid(self, gid: u32)` (`stager.rs:393`) and getter `OwnedPvcStager::owned_dir_gid(&self) -> u32` (`stager.rs:398`). Production callers (`forge-service-stager`) construct `OwnedPvcStager::new(...)` unchanged and therefore always target GID `10082`.
- Updated `ensure_owned_dir_mode(path: &Path, gid: u32)` (`stager.rs:1016-1034`) to unconditionally execute `io(chown(path, None, Some(gid)))?;` (`stager.rs:1025`) before applying `0o2775` (`fs::set_permissions`), with zero `EPERM` swallowing or `ErrorKind` filtering. Executing `chown` before `set_permissions` guarantees both that missing `supplementalGroups: [10082]` fails closed without mutating permissions and that Linux preserves `S_ISGID` (`0o2000`) when transitioning a legacy directory from a foreign GID.
- Propagated `self.owned_dir_gid` through `create_owned_dir_all`, `ensure_owned_dir_tree_modes`, `repair_owned_dir_tree`, and `emit_restart_once` so `/owned`, `/owned/versions`, every `versions/<ver>` subtree, `/owned/staged`, and `/owned/.restart-requested` all receive mode `0o2775` and group `gid`.

### 2. Boot-Time Tree Repair Call Site
- **Startup call chain:**
  1. `stager_bin::run()` at `src/rust/infrastructure/forge-k8s/src/bin/forge-service-stager.rs:202-204` invokes `stager.recover_pending_rotation()` on startup before entering `drive_loop`.
  2. `OwnedPvcStager::recover_pending_rotation(&self)` at `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager.rs:409-417` acquires `.stager.lock`, runs `recover_rotation(&owned_root)?`, and invokes **`repair_owned_dir_tree(&owned_root, self.owned_dir_gid)?`** (`stager.rs:415`) before `sync_dir(&owned_root)`.
  3. `repair_owned_dir_tree` (`stager.rs:1061-1079`) aligns `owned_root` and recursively walks `versions/`, `staged/`, and `.restart-requested/` whenever present (tolerating `NotFound` on a fresh empty `/owned` PVC and failing closed if any entry is not a directory).

### 3. Extended Tests (`stager_tests.rs`)
- All existing stager unit tests exercise the real `chown` + `MetadataExt::gid()` path via `.with_owned_dir_gid(test_owned_dir_gid())` (selecting `10082` when in supplementary groups, or the process's primary in-membership GID `1000` in unprivileged pods).
- Extended `staged_owned_directories_carry_mode_2775_and_repair_legacy_0755_trees` to assert BOTH `dir_mode(&dir) == 0o2775` AND `dir_gid(&dir) == expected_gid` (via `std::os::unix::fs::MetadataExt::gid`) across fresh staging, legacy `0755` repair on v2 stage, `AlreadyActive` replay, and reused `version_dir` activation.
- Added `boot_recovery_repairs_legacy_owned_tree_modes_and_enforces_orchestrator_gid`: proves `recover_pending_rotation()` repairs both a fresh empty `0755` `/owned` root (no `versions/` yet) and a full legacy `0755` multi-version `/owned` tree (`owned`, `versions`, `staged`, `.restart-requested`, `versions/<v1>/**`, `versions/<v2>/**`) to `0o2775` + `expected_gid` without calling `stage_release`.
- Added `default_stager_attempts_real_chown_to_orchestrator_gid_10082`: proves `ORCHESTRATOR_OWNED_GID == 10082`, `OwnedPvcStager::new(...).owned_dir_gid() == 10082`, real `chown(path, None, Some(10082))` executes even on an already-`0o2775` directory (asserting `MetadataExt::gid() == 10082` when in group `10082`, or `Err(K8sError::Io(_))` when absent), and proves `EPERM` is never swallowed on either `recover_pending_rotation()` or `stage_release()` for an ungranted GID.

---

## Verification Evidence

### Fail-First Evidence (against unmodified `0234ec82b` / `a85c12653` `stager.rs`)
Command:
```text
CARGO_TARGET_DIR=/workspace/tmp/target-agy-trap2-continuation cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --lib runtime_release::distribution::stager::tests -- --nocapture
```
Result: **FAILED (8 passed; 2 failed; 0 ignored)**
- `boot_recovery_repairs_legacy_owned_tree_modes_and_enforces_orchestrator_gid` FAILED:
  `assertion left == right failed: startup recover_pending_rotation must repair 0o755 to 0o2775 on .../owned` (`left: 493` / `0o755`, `right: 1533` / `0o2775`).
- `default_stager_attempts_real_chown_to_orchestrator_gid_10082` FAILED:
  `default stager without supplementalGroups: [10082] must fail closed on chown EPERM: ()`.

### Post-Fix Verification (on `602c96488`)
1. `rustfmt --edition 2021 --check src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager.rs src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager_tests.rs`: **PASS (exit 0)**.
2. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-trap2-continuation cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --lib runtime_release::distribution::stager::tests -- --nocapture`: **10 passed, 0 failed, 0 ignored**.
3. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-trap2-continuation cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --bin forge-service-stager`: **4 passed, 0 failed, 0 ignored**.
4. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-trap2-continuation cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test owned_pvc_stager_chart`: **2 passed, 0 failed, 1 ignored**.
5. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-trap2-continuation cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --no-fail-fast`: **204 passed, 1 failed, 21 ignored**.
   - Sole failure: pre-existing `runner_release_credentials_contract::setup_runner_mints_disjoint_release_tokens_and_units_load_them` (explicitly permitted by acceptance criteria).
6. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-trap2-continuation cargo clippy --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --all-targets`: **0 warnings/errors** in `stager.rs`, `stager_tests.rs`, or `forge-service-stager.rs`.
7. Note on downstream consumer outside fence: `src/rust/authoring/forge-scene/tests/release_pvc_stager/stager.rs:424` constructs `OwnedPvcStager::new(...)` directly (still compiles with zero API break); when run in an unprivileged CI pod without `supplementalGroups: [10082]`, that out-of-fence BDD world will need `.with_owned_dir_gid(...)` in a follow-up outside this 4-file fence.

### Build Output Cleanup
- Deleted `/workspace/tmp/target-agy-trap2-continuation` and verified zero `target/` directories exist under `/workspace/homelab` or `/workspace/tmp`.
- Preserved shared `CARGO_HOME` (`/workspace/coverage/cargo`).

Verdict: PASS
