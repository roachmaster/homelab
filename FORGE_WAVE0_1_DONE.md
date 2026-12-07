# Forge Wave 0.1 — Compose `game-cook` into Protected Release Capture (P1 Fix)

- **Branch:** `feature/agy`
- **Base revision (`origin/main`):** `be76d5a95bac5b6767f882ec6c4c9af0e35dac40`
- **Scope:** P1 defect fix composing `game-cook` into the protected release capture path so sealed portal release bundles include cooked `game-assets/` required by `PortalReleaseActor` during Release N -> N+1 archival, while keeping ordinary `make ui-build` and `make ui-check` free of `forge-asset-cook`. No role/portal Cargo build step changes, no `dep_policy.yaml` changes, no `AGENT_WORK.md` edits, and no Wave 1A `portal/` or `studio/` changes.

## Exact new recorded `argv`

The fixed static command used for `BuildStep::Assets` in the protected release capture path and mirrored byte-for-byte in the native portal release actor provenance policy is:

- **Fixed `argv`:** `["/usr/bin/make", "release-assets"]`
- **Recorded manifest command entry (`commands[1]` for `NATIVE_PROFILE`):**
  ```json
  {"argv":["/usr/bin/make","release-assets"],"returncode":0}
  ```
- **Lockstep definitions:**
  - `src/rust/forge-ci-verifier/src/release_inputs/capture.rs` — `RELEASE_ASSETS_ARGV: [&str; 2] = ["/usr/bin/make", "release-assets"]` emitted for `BuildStep::Assets` (no dynamic paths in `argv`).
  - `src/rust/forge-portal-release-actor/src/config.rs` — `artifact_commands_for_profile(profile)` sets `commands[1]` to `{"argv": ["/usr/bin/make", "release-assets"], "returncode": 0}` when `profile == forge_ci_common::native_policy::NATIVE_PROFILE`.
- **Unchanged paths:** `make ui-build`, `make ui-check`, and legacy Jenkins v3 command lists (`artifact_commands()`, `src/rust/forge-portal-release-actor/src/v3_phases.json`) remain unchanged.

## Changes per step

### Step 1 — Fixed `release-assets` entry point in `forge-repo-tools` + `Makefile` (`39e85ba67`)

- `src/rust/forge-repo-tools/src/ui_tools.rs`:
  - Added `build_release_assets(fs, proc, rust_root, archive)` which runs `check_ui_assets(fs, proc, rust_root)` and then `cook_game_assets(fs, proc, rust_root, Some(&assets.join("game-assets")), archive)`, materializing the cooked game bundle as plain regular files inside `<assets>/game-assets/` (reusing `CopyTreeFollowRoot`, skipping `cook-state.json`, no symlinks).
  - Updated `cook_game_assets` to allocate its temporary cook workspace under `target/tmp` when an explicit `out_dir` is provided (keeping standalone `target/game-assets` for default `make game-cook`).
  - Preserved `build_ui_assets` and `check_ui_assets` completely free of `forge-asset-cook`.
- `src/rust/forge-repo-tools/src/lib.rs` & `src/rust/forge-repo-tools/src/assembly.rs`:
  - Re-exported `build_release_assets` and exposed `RepoToolsService::build_release_assets`.
- `src/rust/forge-repo-tools/src/bin/forge-repo/main.rs` & `src/rust/forge-repo-tools/src/bin/forge-repo/subcmds.rs`:
  - Added `forge-repo release-assets` subcommand (no positional args, reads optional `FORGE_COOKED_REPLAY_ARCHIVE`, prints the verification pass line and exactly one `ASSETS <path>` hint line matching `ui check`).
- `Makefile`:
  - Added `release-assets` to `.PHONY`, `help`, and target rule delegating to `forge-repo -- release-assets`.

### Step 2 — Switch `BuildStep::Assets` `argv` in `forge-ci-verifier` (`d6d70878a`)

- `src/rust/forge-ci-verifier/src/release_inputs/capture.rs`:
  - Replaced `vec!["/usr/bin/make".into(), "ui-check".into()]` in `commands()` with the fixed static array `RELEASE_ASSETS_ARGV = ["/usr/bin/make", "release-assets"]`.
- `src/rust/forge-ci-verifier/src/release_inputs/tests/capture.rs`:
  - Updated `role_failure_stops_before_portal_and_only_the_ui_log_can_select_assets` to expect `["/usr/bin/make", "release-assets"]` for `built.portal_commands[1]["argv"]`.
- `src/rust/forge-ci-verifier/README.md`:
  - Updated main portal export description from `make ui-check` to `make release-assets` including cooked game assets.

### Step 3 — Align `artifact_commands_for_profile` in `forge-portal-release-actor` (`b4cee3449`)

- `src/rust/forge-portal-release-actor/src/config.rs`:
  - Updated `artifact_commands_for_profile` for `NATIVE_PROFILE` so `commands[1]` is `{"argv": ["/usr/bin/make", "release-assets"], "returncode": 0}` (byte-for-byte lockstep with `forge-ci-verifier`).
- `src/rust/forge-portal-release-actor/src/actor/tests/plan.rs` (where actor unit tests live; there is no standalone `src/actor_test.rs`):
  - Added `native_proof_rejects_legacy_ui_check_artifact_command` verifying v4 fixtures carry `["/usr/bin/make", "release-assets"]` and that substituting legacy `["/usr/bin/make", "ui-check"]` fails `proof()` with `"Artifact provenance mismatch"`.
- `src/rust/forge-portal-release-actor/src/config/tests/validators.rs`:
  - Added `native_profile_artifact_commands_match_release_assets_argv` verifying native `commands[1]` and unchanged legacy `forge-sdlc-jenkins-v3` commands.
- `src/rust/forge-portal-release-actor/tests/offline_system_and_config.rs`:
  - Tightened `portal_actor_config_validators_and_cli_cover_edge_cases` to assert the full `commands[1]` JSON object `{"argv": ["/usr/bin/make", "release-assets"], "returncode": 0}`.

### Step 4 — Require cooked `game-assets` in `seal_portal_artifacts` (`554141dde`)

- `src/rust/forge-ci-verifier/src/artifacts/seal.rs`:
  - Defined `REQUIRED_PORTAL_ASSETS: [&str; 9]`, extending the 6 core UI files (`assets/index.html`, `assets/main.js`, `assets/worker.js`, `assets/style.css`, `assets/app.wasm`, `assets/manifest.json`) with:
    - `assets/game-assets/manifest.json`
    - `assets/game-assets/levels/room-one.json`
    - `assets/game-assets/levels/traversal-yard.json`
  - Returns `"artifact_assets_incomplete"` when any required file is missing; `walk_assets` continues rejecting symlinks and non-regular entries.
- `src/rust/forge-ci-verifier/tests/host_boundaries.rs`:
  - Updated `fixture()` to populate the three cooked game-asset files and updated expected sealed portal `file_count` from `7` to `10` (1 binary + 6 UI assets + 3 cooked game assets).

### Step 5 — Regression tests authored as source (`e2f5a1220`)

- **(a) `forge-repo-tools`:**
  - `src/rust/forge-repo-tools/src/ui_tools_test.rs`:
    - Added `check_ui_assets_verifies_ui_builds_without_invoking_forge_asset_cook` (complementing Wave 0's `build_ui_assets_omits_forge_asset_cook`) proving neither `ui-build` nor `ui-check` invokes `forge-asset-cook` or copies game assets.
    - Added `build_release_assets_composes_ui_check_and_game_cook_into_assets_game_assets` proving `release-assets` runs `ui-check` (10 calls, no `forge-asset-cook`) followed by `forge-asset-cook` (11th call, with `archive: None` and `Some("/tmp/replay.tar")`), creates a temp dir under `target/tmp`, and copies the cooked output via `CopyTreeFollowRoot` into `<assets>/game-assets` skipping `cook-state.json`.
  - `src/rust/forge-repo-tools/tests/cli_offline.rs`:
    - Added `release-assets --help` success and `release-assets extra` rejection checks.
- **(b) `forge-ci-verifier`:**
  - `src/rust/forge-ci-verifier/tests/host_boundaries.rs`:
    - Added `seal_portal_artifacts_requires_all_three_cooked_game_assets` verifying `seal_portal_artifacts` succeeds with 10 files (exact bytes and manifest rows for all 3 game assets) and fails with `"artifact_assets_incomplete"` (leaving no `.artifacts` directory) whenever any one of the 3 game-asset files is omitted.
- **(c) `forge-portal-release-actor`:**
  - `src/rust/forge-portal-release-actor/src/actor/tests/plan.rs`:
    - Added `NativeReleaseSpec`, `write_native_v4_release_packet`, and `native_release_n_to_n_plus_1_proof_plan_and_archive_succeed_with_release_assets` exercising `proof()`, `invoke("plan", ...)`, and `archive()` across a full Release N -> Release N+1 transition using `["/usr/bin/make", "release-assets"]`, confirming Release N's cooked `game-assets/{manifest.json, levels/room-one.json, levels/traversal-yard.json}` are staged in Release N, archived verbatim under `replay_archive_root/<manifest_sha256>` when Release N+1 is planned, and remain idempotent under direct `archive()`.

### Step 6 — Completion marker (this commit)

- Added `FORGE_WAVE0_1_DONE.md` at the repository root recording the fix, exact new `argv`, updated fixtures, constraints, and commit list.

## Every mirrored fixture & test updated

| File | Update |
|---|---|
| `src/rust/forge-ci-verifier/src/release_inputs/tests/capture.rs` | Updated `built.portal_commands[1]["argv"]` expectation from `["/usr/bin/make", "ui-check"]` to `["/usr/bin/make", "release-assets"]`. |
| `src/rust/forge-ci-verifier/tests/host_boundaries.rs` | Added `game-assets/manifest.json`, `game-assets/levels/room-one.json`, and `game-assets/levels/traversal-yard.json` to `fixture()`; updated portal `file_count` expectations from `7` to `10` in `artifact_capture_is_real_bound_and_replay_checks_every_byte` and `protected_main_inventory_requires_every_declared_binary_and_sealed_portal_assets`; added `seal_portal_artifacts_requires_all_three_cooked_game_assets`. |
| `src/rust/forge-portal-release-actor/src/actor/tests/plan.rs` | Existing v4 `release_fixture` already derives `commands` from `artifact_commands_for_profile`; added `native_proof_rejects_legacy_ui_check_artifact_command` and the native v4 `write_native_v4_release_packet` / `native_release_n_to_n_plus_1_proof_plan_and_archive_succeed_with_release_assets` N -> N+1 transition test. |
| `src/rust/forge-portal-release-actor/src/config/tests/validators.rs` | Added `native_profile_artifact_commands_match_release_assets_argv` checking exact native `commands[1]` and unchanged v3 fallback. |
| `src/rust/forge-portal-release-actor/tests/offline_system_and_config.rs` | Tightened native `artifact_commands_for_profile` assertion from `argv[0]` only to the full `{"argv": ["/usr/bin/make", "release-assets"], "returncode": 0}` object. |
| `src/rust/forge-repo-tools/src/ui_tools_test.rs` | Added `check_ui_assets_verifies_ui_builds_without_invoking_forge_asset_cook` and `build_release_assets_composes_ui_check_and_game_cook_into_assets_game_assets`. |
| `src/rust/forge-repo-tools/tests/cli_offline.rs` | Added `release-assets --help` and unexpected-argument checks. |

*Note:* `src/rust/forge-portal-release-actor/src/v3_phases.json` retains `"ui-check"` intentionally for the legacy Jenkins v3 profile and was not modified.

## Constraints & verification status

- **Build / test execution:** **Not run** in this pod per standing rule (no `cargo build`/`test` and no `make` verification runs). All regression tests in Step 5 were authored as source only; compilation and test execution are deferred to CI / downstream verification.
- **File size limit (< 999 lines):** Verified via `wc -l` across all 15 modified Rust files; largest modified file is `src/rust/forge-portal-release-actor/src/actor/tests/plan.rs` at `828` lines (next largest: `src/rust/forge-repo-tools/src/bin/forge-repo/subcmds.rs` at `774` lines).
- **Safety & scope guards:** `unsafe_code = "forbid"` preserved; `AGENT_WORK.md` and `dep_policy.yaml` untouched; `make ui-build` and `make ui-check` remain free of `forge-asset-cook`.

## Commit list (`feature/agy`, atop `origin/main` `be76d5a95`)

1. `39e85ba67` — `feat(forge-repo-tools): add release-assets entry point composing ui-check and game-cook (Wave 0.1 step 1)`
2. `d6d70878a` — `fix(forge-ci-verifier): switch BuildStep::Assets argv to make release-assets (Wave 0.1 step 2)`
3. `b4cee3449` — `fix(forge-portal-release-actor): align native artifact_commands_for_profile with make release-assets (Wave 0.1 step 3)`
4. `554141dde` — `fix(forge-ci-verifier): require cooked game-assets in seal_portal_artifacts (Wave 0.1 step 4)`
5. `e2f5a1220` — `test(release-assets): add regression tests for release-assets capture, sealing, and N->N+1 actor transition (Wave 0.1 step 5)`
6. *(this commit)* — `docs(wave0.1): record Wave 0.1 release-assets completion in FORGE_WAVE0_1_DONE.md (Wave 0.1 step 6)`
