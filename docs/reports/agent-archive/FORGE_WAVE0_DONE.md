# Forge Wave 0 — Guard Unlock & Contract Freeze (`forge-repo-tools`)

- **Branch:** `feature/agy`
- **Base revision (`origin/main`):** `2b0489f7f6cbadc1036c3f68d4b69a82f3a79d12`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`
- **Scope:** Wave 0 ONLY — guard unlock and contract freeze in `forge-repo-tools` plus Wave 1 sub-compartment placeholder directories. No crates moved, no new crates created, no `dep_policy.yaml` edits, no `AGENT_WORK.md` edits, and `forge-ci-verifier` untouched.

## Changes per step

### Prerequisite — Unblock baseline `forge-repo-tools` compilation (`b669f5afd`)
- `src/rust/forge-repo-tools/src/rust_syntax/model.rs`: raised `SKIP_DIRS` visibility from `pub(super)` to `pub(crate)` so `rust_syntax/mod.rs`'s `pub(super) use model::SKIP_DIRS;` compiles.
- `src/rust/forge-repo-tools/src/boot/tests/conformance.rs`: added missing `forge_core::io_client::IoClient` and `forge_core::provider::Factory` trait imports broken by an earlier test-move refactor on `origin/main`.

### Step 1 — Sub-compartment-aware local dependency path resolution (`95a221013`)
- `src/rust/forge-repo-tools/src/check_dependencies/validate.rs`: replaced `rust_root.join(target)` with `expected_local_package_path()`, resolving each local dependency's expected directory from `packages[target]["manifest_path"]`'s parent directory (failing closed on an empty/invalid `manifest_path` string, and falling back to `rust_root.join(target)` only if `manifest_path` is omitted in synthetic test metadata).
- `src/rust/forge-repo-tools/src/check_dependencies/tests/offline.rs`: populated `manifest_path` in `valid_packages` and added `validate_packages_resolves_nested_sub_compartment_manifest_paths` proving nested `kernel/forge-core` crates validate when `dep.path` matches `manifest_path.parent()` and reject stale flat paths or empty `manifest_path` values.

### Step 2 — Generic WASM expansion rules & `forge-playtest-web` playtest delta (`49b966432`, `88f869e94`)
- `src/rust/forge-repo-tools/src/check_dependencies/check.rs` (the runner module extracted from `check_dependencies/mod.rs` in prior commit `2a7df4227`):
  - Added a generic, declarative `WasmExpansionRule` + `WasmTrees` verifier (`verify_wasm_expansion_rule` and `verify_zero_wasm_expansion_rules`) that skips crates not present in workspace metadata gracefully and enforces `wasm_tree == native_tree + allowed_delta` (with `forbidden_native` checks) when present.
  - Wired `ZERO_WASM_EXPANSION_RULES` (`allowed_delta = &[]`) for `forge-ui-web`, `forge-portal-web`, `forge-studio-web`, and `forge-studio`.
  - Wired `playtest_wasm_rule()` to apply the `WASM_PLAYTEST_PROFILE` delta check to `forge-playtest-web` when present, falling back to `forge-ide-web` until Wave 1 extraction removes/splits it, and skipping gracefully if neither is present.
- `src/rust/forge-repo-tools/src/check_dependencies/tests/offline.rs`: added unit tests `zero_wasm_expansion_rules_skip_absent_and_native_and_enforce_present_web_crates` and `playtest_wasm_delta_rule_prefers_forge_playtest_web_and_enforces_exact_delta`.

### Step 3 — Recursive sub-compartment crate discovery in `boot_check` (`cc2836107`)
- `src/rust/forge-repo-tools/src/boot_check.rs`: updated `verify_inventory` to walk both top-level `src/rust/forge-*` crates and one level of non-hidden, non-`target` sub-compartment directories (`src/rust/<compartment>/forge-*`), requiring both `Cargo.toml` and `src/boot/mod.rs`, and failing closed on duplicate crate names.
- `src/rust/forge-repo-tools/src/boot_check_test.rs`: updated `InventoryWithUnregisteredBoot` for `Cargo.toml` checks and added `verify_inventory_discovers_sub_compartment_crates_and_ignores_non_crates` covering nested crates, empty sub-compartment folders with `.gitkeep`, and directories lacking `Cargo.toml`.

### Step 4 — Split `ui-build` and explicit `game-cook` subcommand (`8209444b6`)
- `src/rust/forge-repo-tools/src/ui_tools.rs`:
  - `build_ui_assets(fs, proc, rust_root)` now builds the `forge-ide-web` WASM bundle and runs `forge-ui-assets` ONLY — it no longer invokes `forge-asset-cook` or copies `game-assets`.
  - Extracted `cook_game_assets(fs, proc, rust_root, out_dir, archive)` to invoke `forge-asset-cook` and copy the resolved cooked output (excluding `cook-state.json`) to `out_dir` or `src/rust/target/game-assets/cook-*/game-assets`.
- `src/rust/forge-repo-tools/src/ui_tools_test.rs`: added unit tests verifying `build_ui_assets` never invokes `forge-asset-cook` or copies game assets, and `cook_game_assets` invokes `forge-asset-cook` (with optional `--out` and `--archive`) without invoking UI build commands.
- `src/rust/forge-repo-tools/src/lib.rs`, `assembly.rs`, `ui_qa.rs`, `src/bin/forge-repo/main.rs`, `src/bin/forge-repo/subcmds.rs`, `Makefile`, `tests/cli_offline.rs`:
  - Re-exported `cook_game_assets` and exposed `RepoToolsService::cook_game_assets`.
  - Added CLI subcommand `forge-repo game-cook [--out <PATH>] [--archive <PATH>]` (honoring `FORGE_COOKED_REPLAY_ARCHIVE` when `--archive` is omitted) and `make game-cook`.
  - Preserved `ui_qa.rs` browser journey playtest assets by explicitly calling `cook_game_assets(..., Some(&assets.join("game-assets")), None)` after `build_ui_assets` in the `generated-assets` QA stage.

### Step 5 — Wave 1 sub-compartment placeholder directories (`d9aa79fec`)
- Created 9 empty placeholder directories under `src/rust/` with `.gitkeep`:
  - `src/rust/kernel/.gitkeep`
  - `src/rust/runtime/.gitkeep`
  - `src/rust/ui/.gitkeep`
  - `src/rust/game/.gitkeep`
  - `src/rust/games/.gitkeep`
  - `src/rust/studio/.gitkeep`
  - `src/rust/portal/.gitkeep`
  - `src/rust/control-plane/.gitkeep`
  - `src/rust/authoring/.gitkeep`
- Added a Wave 1 placeholder comment above `members` in `src/rust/Cargo.toml` without modifying `members` or `[workspace.dependencies]`.

## Generic / graceful implementations for not-yet-existing crates

1. **Module split (`check_dependencies/mod.rs` vs `check.rs`):** `check_dependencies/mod.rs` is now a 14-line module facade; the dependency-check runner lives in `src/rust/forge-repo-tools/src/check_dependencies/check.rs`, where the Step 2 rules are implemented.
2. **Zero-WASM-expansion crates (`forge-ui-web`, `forge-portal-web`, `forge-studio`, `forge-studio-web`):**
   - `forge-ui-web`, `forge-portal-web`, and `forge-studio-web` do not exist yet in the workspace or `dep_policy.yaml`, so `verify_wasm_expansion_rule` checks `packages.get(rule.package)` and skips absent crates gracefully without calling `cargo tree`.
   - `forge-studio` **already exists** in the workspace as a native backend server crate (`tokio`, `tokio-postgres`, `nix`, `crate_types = ["lib"]` + binary, no `cdylib`), whose `wasm32-unknown-unknown` dependency tree differs substantially from its Linux native tree. To avoid breaking `make check-deps` on the current workspace while still supporting a future WASM `cdylib` studio crate, `ZERO_WASM_EXPANSION_RULES` gates `forge-studio` with `require_cdylib: true` and also includes `forge-studio-web` (`require_cdylib: false`).
3. **Playtest WASM delta target (`forge-playtest-web` vs `forge-ide-web`):**
   - `forge-playtest-web` does not exist yet and `forge-ide-web` still holds `[target.'cfg(target_arch = "wasm32")'.dependencies]` for `forge-game-runtime` and `sha2`.
   - `playtest_wasm_rule()` selects `"forge-playtest-web"` whenever it is present in workspace metadata, falls back to `"forge-ide-web"` while `"forge-playtest-web"` is absent (preserving live guard enforcement today), and skips gracefully if neither crate exists.

## Verification

All checks ran offline (`--offline --locked`) with `CARGO_HOME=/workspace/coverage/cargo` and `CARGO_TARGET_DIR=/workspace/coverage/target` after Step 5 (`d9aa79fec`):

- `forge-repo check-deps src/rust`: **PASS** (21 negative fixtures rejected, all consumer and WASM profile checks passed).
- `forge-repo check-imports --strict src/rust/forge-repo-tools`: **PASS** (`0 error(s), 0 warning(s)`).
- `forge-repo rust-ast src/rust --max-lines 999`: **PASS** (`0 file(s) over limit`; max modified Rust file is `subcmds.rs` at 759 lines).
- `cargo clippy -p forge-repo-tools --all-targets -- -D warnings`: **PASS** (0 warnings).
- `cargo test -p forge-repo-tools --no-fail-fast`:
  - Unit tests (`--lib`): **78 passed, 0 failed**.
  - Integration tests: `affected_checkout` (1/1), `cli_offline` (1/1), `consumer` (13/13), `offline_batch7c_subcmds` (1/1), `offline_batch7d_check_imports` (1/1), `offline_cli_and_ports` (2/2), `pin_and_conflict_component` (4/4), `subcmds_and_checks_offline` (2/2) — all **PASS**.
  - `cicd_audit`: 15/16 passed; 1 **pre-existing** failure (`push_triggers_are_unfiltered_and_main_portal_export_is_enforced` reading `src/rust/forge-ci-verifier/src/admission.rs`, which is being refactored by another agent and explicitly out of scope).
- `forge-repo game-cook --help`, `ui --help`, `boot-check --help`: **PASS**.
- `forge-repo boot-check src/rust`: confirmed the 9 new empty sub-compartment folders are skipped cleanly; stopped at pre-existing `boot-check.yaml` mismatch (`Missing suites: ["forge-agent", "forge-ide"]`, out of scope).
- `forge-repo check-process-exec src/rust`: 0 findings in `forge-repo-tools`; 4 **pre-existing** findings in `forge-ci-verifier` and `forge-clients` (out of scope).
- `forge-scene --test bdd_forge_repo_ui_qa`: blocked by a **pre-existing** compile error in unrelated `forge-usage/src/store/service/usage_store.rs` (`unresolved import super::model`, out of scope).

## Commit list (`feature/agy`, atop `origin/main` `2b0489f7f`)

1. `b669f5afd` — `fix(forge-repo-tools): restore SKIP_DIRS visibility and boot test trait imports`
2. `95a221013` — `feat(forge-repo-tools): resolve local dep paths from cargo metadata manifest_path`
3. `49b966432` — `feat(forge-repo-tools): add generic WASM expansion rules and playtest-web target`
4. `cc2836107` — `feat(forge-repo-tools): discover sub-compartment crates in boot_check inventory`
5. `8209444b6` — `feat(forge-repo-tools): split ui-build from explicit game-cook subcommand`
6. `88f869e94` — `style(forge-repo-tools): extract WasmTrees struct for clippy and rustfmt`
7. `d9aa79fec` — `chore(workspace): add 9 Wave 1 sub-compartment placeholder directories`
8. *(this commit)* — `docs(wave0): record Wave 0 completion in FORGE_WAVE0_DONE.md`
