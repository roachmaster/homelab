# Forge Main Branch Test Pass Results

- **Tree:** `main` at `2ac697d817193f7350b7e19fe3cded453d66d8b3` (`2ac697d8`, includes `692d72fe` and PR #123)
- **Date:** `2026-12-09`
- **Scope:** Full pass, steps 1–8 (compile, unit tests, and in-memory component tests on Mission Control pod)
- **Branch:** `feature/agy`
- **Toolchain:**
  - `rustc --version`: `rustc 1.97.1 (8bab26f4f 2026-07-14)`
  - `node --version`: `v18.20.4`
  - `rustup target list --installed`: `wasm32-unknown-unknown`, `x86_64-unknown-linux-gnu`
  - `CARGO_HOME`: `/workspace/coverage/cargo`
  - `TMPDIR`: pod default (`/tmp`)
- **Disk check at start:** `/` has `66G` available (`65%` used; threshold `>= 15G`).

## Step Results

### Step 1: Workspace membership and dependency policy gate — PASS

- **Command:** `make check-deps`
- **Status:** PASS
- **Duration:** `9s`
- **Disk check:** `/` had `66G` available (`65%` used).
- **Result:** `31 shipping packages checked`; `392 distinct package identities across the ten shipping locks`; `PASS: 31 workspace packages satisfy the direct dependency policy and acyclic package graph`; `PASS: 29 in-memory negative architecture fixtures rejected`; `PASS: 40 independently resolved consumer profiles`.
- **Log:** `/workspace/step-logs/pass2-step1-check-deps.log`

### Step 2: Build and type-check all workspaces — PASS

- **Command:** `make build ALL_FEATURES=1`, then `make check ALL_FEATURES=1`
- **Status:** PASS
- **Duration:** `990s` (`16m30s`: `make build ALL_FEATURES=1` `653s`, `make check ALL_FEATURES=1` `337s`)
- **Disk check:** `/` had `66G` available (`65%` used).
- **Result:** All workspaces built and checked cleanly (`BUILD_RC=0`, `CHECK_RC=0`).
- **Log:** `/workspace/step-logs/pass2-step2-build-check.log`


### Step 3: Compile debug test executables — PASS

- **Command:** `make test-compile ALL_FEATURES=1`
- **Status:** PASS
- **Duration:** `42s`
- **Disk check:** `/` had `66G` available (`65%` used).
- **Result:** All debug test executables across all workspaces compiled cleanly (`STEP3_RC=0`).
- **Log:** `/workspace/step-logs/pass2-step3-test-compile.log`


### Step 4: Compile UI WASM modules, native asset generator, and hosts — PASS

- **Command:** `make ci-ui-compile`
- **Status:** PASS
- **Duration:** `47s`
- **Disk check:** `/` had `66G` available (`65%` used).
- **Result:** All three browser WASM modules plus native asset generator and hosts compiled cleanly (`STEP4_RC=0`).
- **Log:** `/workspace/step-logs/pass2-step4-ci-ui-compile.log`


### Step 5: Unit and in-memory component tests — PASS

- **Command:** `FORGE_DISABLE_DISPOSABLE_POSTGRES=1 make test ALL_FEATURES=1` (completed across all 10 workspace sets in order: sets 1–6 in `run2`, set 7 `authoring` in `sets-7-to-10`, sets 8–10 `infrastructure`/`interfaces`/`applications` in `sets-8-to-10`)
- **Status:** PASS
- **Duration:** `1231s` across the passing runs (`579s` sets 1–6 in `run2` + `392s` set 7 in `sets-7-to-10` + `260s` sets 8–10 in `sets-8-to-10`)
- **Disk check:** `/` had `66G` available (`65%` used).
- **Fixes applied during Step 5:**
  - `9f294d22b`: `fix(forge-mcp): use trusted temp dir fallback in OAuthFixture for non-sticky /tmp`
  - `d7f1d0ea1`: `fix(forge-scene): use trusted temp dir fallback for non-sticky /tmp in cooldown and saga harnesses`
- **Result:** All 10 shipping workspace sets (`kernel`, `ci`, `ui`, `ide`, `runtime`, `game`, `authoring`, `infrastructure`, `interfaces`, `applications`) passed with `FORGE_DISABLE_DISPOSABLE_POSTGRES=1` and `ALL_FEATURES=1` (`SETS_8_TO_10_RC=0`). Note: `forge-host::host::runner::http::tests::dispatch::serving_a_health_request_and_stopping_releases_the_loopback_listener` failed once transiently ("stopped server left a listener") in `sets-7-to-10` and passed cleanly on rerun in `sets-8-to-10`.
- **Logs:** `/workspace/step-logs/pass2-step5-test-all-features-run2.log`, `/workspace/step-logs/pass2-step5-sets-7-to-10.log`, `/workspace/step-logs/pass2-step5-sets-8-to-10.log`

### Step 6: Boot check — PASS

- **Command:** `cargo run --manifest-path src/rust/authoring/Cargo.toml --locked --offline -p forge-repo-tools --bin forge-repo -- boot-check`
- **Status:** PASS
- **Duration:** `757s` (`12m37s`)
- **Disk check:** `/` had `66G` available (`65%` used).
- **Result:** `Forge boot check passed 45 suites and 206 tests` (`STEP6_RC=0`).
- **Log:** `/workspace/step-logs/pass2-step6-boot-check.log`

### Step 7: In-memory backend integrations — PASS

- **Command:** `FORGE_DISABLE_DISPOSABLE_POSTGRES=1 make backend-suites SCOPE=branch`
- **Status:** PASS
- **Duration:** `214s` (`3m34s`)
- **Disk check:** `/` had `66G` available (`65%` used).
- **Result:** All branch-scoped in-memory backend suites passed with 0 failures (`Test summary OK: 2 suite(s), 15 passed, 0 failed, 0 ignored` on final BDD suites; `STEP7_RC=0`).
- **Log:** `/workspace/step-logs/pass2-step7-backend-suites.log`

### Step 8: Compiled modules and generated assets check — PASS

- **Command:** `make ui-check`
- **Status:** PASS
- **Duration:** `17s`
- **Disk check:** `/` had `66G` available (`65%` used).
- **Result:** `PASS: deterministic generated assets, JavaScript grammar, real WASM ABI, isolated worker faults and input-presentation checks` (`STEP8_RC=0`).
- **Log:** `/workspace/step-logs/pass2-step8-ui-check.log`

Verdict: GREEN
