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

### Step 8: UI check — PASS (node-base image re-run; supersedes forge-base run)

- **Environment (re-run):** Mission Control pod (`localhost/forge-base:rust-1.97.1-bookworm-node-v1`)
  - `node --version`: `v18.20.4` (`/usr/bin/node`)
  - `cargo --version`: `cargo 1.97.1 (c980f4866 2026-06-30)` (`/usr/local/cargo/bin/cargo`)
  - `rustc --version`: `rustc 1.97.1 (8bab26f4f 2026-07-14)`
  - `CARGO_HOME`: `/workspace/coverage/cargo`
- **Command:** `make ui-check`
- **Status:** PASS
- **Duration:** `8s` (`RC=0`, warm workspace build cache)
- **Disk check:** `/` had `79G` available (`58%` used; threshold `>= 15G`).
- **Supersedes prior runs:** This run supersedes the earlier `forge-base` pod run (`/workspace/step-logs/main-step8-ui-check.log`, `55s`, FAIL — had `rustc 1.97.1`/`cargo` and passed WASM/asset builds and reproducibility, but lacked `node`) and the intermediate `forge-native-ci:noble-v1` pod attempt (`0s`, FAIL — had `node v18.19.1` but lacked `cargo`/`rustc`). Running in `localhost/forge-base:rust-1.97.1-bookworm-node-v1` provides both the Rust 1.97.1 toolchain and `node v18.20.4` in the same pod, allowing `make ui-check` to execute end-to-end without any code changes.
- **Result:** `PASS: deterministic generated assets, JavaScript grammar, real WASM ABI, isolated worker faults and input-presentation checks` (both reproducible 5-asset Portal builds, Portal/Workbench/Playtest/Studio WASM ABI and wire-parity checks, generated-worker fault harness, and input/source/checkbox/flow-diagram/list-detail presentation checks all passed).
- **Log:** `/workspace/step-logs/main-step8-uicheck-nativeci.log`

Verdict: GREEN — Steps 6–8 all PASS (Step 6 boot-check PASS, Step 7 backend-suites SCOPE=branch PASS, Step 8 make ui-check PASS in localhost/forge-base:rust-1.97.1-bookworm-node-v1 in 8s).

