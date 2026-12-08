# Forge Main Branch Test Pass Results

- **Tree:** `main` at `cb7560a88e999dfeaf44d46859b149d9c03052d7` (`cb7560a8`)
- **Branch:** `feature/agy`
- **Environment:** Mission Control pod (`/workspace/homelab`), `rustc 1.97.1 (8bab26f4f 2026-07-14)`
- **Disk check at start:** `/` has `95G` available (`50%` used; threshold `>= 15G`).

## Steps 1–5 (Completed in earlier run — not re-run)

Steps 1–5 already PASSED on this same Rust code (the tree merged as PR #118; `main cb7560a8` adds only chart/YAML changes on top):
- Step 1: `check-deps` — PASS (prior run)
- Step 2: `make build` — PASS (prior run)
- Step 3: `make check`, `make test-compile` — PASS (prior run)
- Step 4: `make ci-ui-compile` — PASS (prior run)
- Step 5: `FORGE_DISABLE_DISPOSABLE_POSTGRES=1 make test ALL_FEATURES=1` across all ten workspaces — PASS (prior run)

## Steps 6–8

### Step 6: Boot check — PASS

- **Command:** `cargo run --manifest-path src/rust/authoring/Cargo.toml --locked --offline -p forge-repo-tools --bin forge-repo -- boot-check`
- **Status:** PASS (after `make fetch-locked` to populate empty pod Cargo registry and fix `112a6bbdb`)
- **Duration:** `46s` (verified run; initial cold run took `722s` and surfaced `forge-mcp / forge_mcp did not pass the register/freeze/create/acquire/execute test`)
- **Fix applied:** `112a6bbdb` (`fix(forge-mcp): mount api boot module under crate::boot for boot-check`) — `forge-mcp/src/boot/mod.rs` previously only re-exported `crate::api::boot::*`, so unit tests ran under `api::boot::` rather than `boot::`.
- **Result:** `Forge boot check passed 45 suites and 206 tests`
- **Logs:** `/workspace/step-logs/main-step6-boot-check.log` (initial failure), `/workspace/step-logs/main-step6-boot-check-run2.log` (PASS)

### Step 7: In-memory backend integrations — PASS

- **Command:** `FORGE_DISABLE_DISPOSABLE_POSTGRES=1 make backend-suites SCOPE=branch`
- **Status:** PASS (after fixes `2823ad5b2` and `086806c67`)
- **Duration:** `411s` (`6m51s`; initial run failed at `133s` on `worker::cooldown::tests::record_withholds_then_expires` because the pod `/tmp` mount is `02777` without the sticky bit)
- **Fixes applied:**
  - `2823ad5b2` (`fix(forge-work): pick trusted temp dir for cooldown test when /tmp lacks sticky bit`)
  - `086806c67` (`fix(forge-mcp): pick trusted temp dir for presence tests when /tmp lacks sticky bit`)
- **Disk check:** `/` had `94G` available (`50%` used; threshold `>= 15G`).
- **Logs:** `/workspace/step-logs/main-step7-backend-suites-run2.log` (initial failure), `/workspace/step-logs/main-step7-backend-suites-run3.log` (PASS)

### Step 8: UI check — FAIL

- **Command:** `make ui-check`
- **Status:** FAIL (missing `node` binary in pod image)
- **Duration:** `55s`
- **Disk check:** `/` had `94G` available (`50%` used; threshold `>= 15G`).
- **Notes:** Both WASM/asset build passes (`forge_portal_web.wasm`, `forge_game_scout.wasm`, `studio_worker.wasm`, `forge-ui-assets` emitting 5 Portal assets twice) and the generated-asset reproducibility check succeeded; failure occurred at the first JS/ABI check (`node --check main.js`) because `node` is not installed anywhere in this pod container.
- **First error excerpt:**
  ```text
  forge-repo: process error: spawn node: failed to spawn node: No such file or directory (os error 2)
  make: *** [Makefile:325: ui-check] Error 1
  ```
- **Log:** `/workspace/step-logs/main-step8-ui-check.log`

Verdict: NOT GREEN — Step 8 (make ui-check) failed because node is not installed in the Mission Control pod image.

