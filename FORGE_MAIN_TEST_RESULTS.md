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

### Step 8: UI check — FAIL (native CI image re-run; supersedes forge-base run)

- **Environment (re-run):** Mission Control pod (`localhost/forge-native-ci:noble-v1`, Ubuntu 24.04.5 LTS)
  - `node --version`: `v18.19.1` (`/usr/bin/node`)
  - `cargo --version`: not found (`bash: line 11: cargo: command not found`; no `cargo` or `rustc` installed or mounted in the pod; `/usr/local/cargo/bin` does not exist)
  - `CARGO_HOME`: `/workspace/coverage/cargo`
- **Command:** `make ui-check`
- **Status:** FAIL (missing `cargo` / Rust toolchain in native CI pod image)
- **Duration:** `0s` (`RC=2`)
- **Disk check:** `/` had `86G` available (`54%` used; threshold `>= 15G`).
- **Supersedes prior run:** This run supersedes the earlier `forge-base` pod run (`/workspace/step-logs/main-step8-ui-check.log`, `55s`, FAIL) which had `rustc 1.97.1`/`cargo` and passed both WASM/asset builds (`forge_portal_web.wasm`, `forge_game_scout.wasm`, `studio_worker.wasm`, `forge-ui-assets`) and the generated-asset reproducibility check, but lacked `node`. The `localhost/forge-native-ci:noble-v1` image (`native-ci-image.containerfile`) provides `node v18.19.1` (plus `postgresql-16`, `nats-server`, `helm`, and `cargo-llvm-cov`) but does not bake in `cargo`/`rustc` and no Rust toolchain was mounted into this pod. Because `make ui-check` invokes `cargo run ... -p forge-repo-tools --bin forge-repo -- ui check` (and `forge-repo ui check` itself runs `cargo` builds before `node --check`), Step 8 requires both `cargo`/`rustc` (with `wasm32-unknown-unknown`) and `node` in the same pod. No code defect was exposed.
- **First error excerpt:**
  ```text
  /bin/sh: 1: cargo: not found
  make: *** [Makefile:325: ui-check] Error 127
  ```
- **Log:** `/workspace/step-logs/main-step8-uicheck-nativeci.log`

Step 8 re-run in progress (node-base image)

