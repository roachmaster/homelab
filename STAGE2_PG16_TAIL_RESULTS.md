# Stage-2 PG16 Tail — Remaining Census Failures (Defect Slice)

- **Base revision:** `d304ddac74faa9aad93c3f6f1070e2cabd092439` (`origin/main`, PR #222)
- **Date (UTC):** `2026-12-13`
- **Fence respected:** Only `src/rust/runtime/forge-postgres/tests/kernel_slice2_dual_write.rs` (plus this results file) modified. Zero production `forge-postgres`/`forge-work`/`forge-ci-common` code or SQL migrations/verifiers touched. Zero tests deleted, ignored, or assertion-weakened.

---

## Per-Item Diagnosis and Disposition

### Item 1: `kernel_slice2_dual_write.rs` — `coding_worker_review_and_kernel_outbox_relay_dual_write_atomically_on_pg16`

- **Symptom:** Fails on PG16 with `SQLSTATE 22023 "Invalid normalized attempt usage JSON"` at `worker.publish(...)` (line ~227).
- **Root cause:** **Stale / ad-hoc test fixture** in `src/rust/runtime/forge-postgres/tests/kernel_slice2_dual_write.rs:217-222`.
  - The test passed an ad-hoc 4-key JSON object with integer counters and non-contract keys (`{"input_tokens": 1800, "output_tokens": 650, "latency_ms": 3100, "model": "gpt-5"}`).
  - Both SQL and production Rust agree identically on the exact 7-key normalized attempt usage JSON contract:
    - **SQL contract:** `forge_coding_worker_api.publish(...)` (`src/resources/deploy/mission-control/sql/migrations/0036_event_stream_actor_cause.sql:385-387` and `0010_coding_execution_and_usage.sql:1461-1463`) calls `forge_coding_worker_api._validate_usage_json(jsonb)` (`src/resources/deploy/mission-control/sql/migrations/0010_coding_execution_and_usage.sql:620-659`, extended by `0018_coding_grok_provider.sql:71-79` and `0019_coding_muse_provider.sql:71-79`). It requires exact 7 keys (`input_tokens`, `output_tokens`, `cached_input_tokens`, `total_tokens`, `source`, `coverage`, `session_provenance`), decimal-string counters matching `^(0|[1-9][0-9]{0,39})$` (or `null`), `source` in `('codex-exec-turn-v1', 'agy-result-v1', 'grok-headless-end-v1', 'muse-run-usage-v1')`, `coverage` in `('complete', 'partial', 'unknown')`, and `session_provenance` in `('fresh_session', 'unverified_baseline')`.
    - **Production Rust contract (identical):** `forge_usage::types::attempt::normalize_attempt_usage` (`src/rust/runtime/forge-usage/src/types/attempt.rs:76-165`) emits this exact 7-key object (`source = "codex-exec-turn-v1"` and `total_tokens = input + output` for `"codex"`), `forge_usage::store::snapshot::validate_attempt_usage` (`src/rust/runtime/forge-usage/src/store/snapshot.rs:10-73`) enforces the same 7-key schema, and `rc_consumer_harness.rs:189-197` passes the same 7-key shape.
  - Downstream steps in the test (`reconcile`, `queue_review`, `review_claim`, `review_renew`, `review_finish`, `LoadTimeline`, `ListChildren`, `Cancel`) were also audited against passing PG16 sibling suites (`kernel_round2_postgres.rs:319-335`, `kernel_round3_postgres.rs:502-516`) and `kernel_dual_write_worker.rs:546-606`; no further fixture violations were found.
- **Which side was stale:** Test fixture (`src/rust/runtime/forge-postgres/tests/kernel_slice2_dual_write.rs:217-222`).
- **Disposition:** **FIXED IN-FENCE.** Aligned `kernel_slice2_dual_write.rs:217-225` to the exact 7-key normalized attempt usage JSON matching the test's `codex-author` (`"backend": "codex"`) profile:
  `{"input_tokens": "1800", "output_tokens": "650", "cached_input_tokens": "0", "total_tokens": "2450", "source": "codex-exec-turn-v1", "coverage": "complete", "session_provenance": "fresh_session"}`.
  Zero assertions weakened.

---

### Item 2: `native_ci_v4.rs` (`native_v4_and_historical_main_receipts_require_their_actual_closed_commands`) + `delivery_workers_scalar.rs` (`observed_main_retry_can_qualify_a_release_using_its_own_action`)

- **Disposition:** **STOPPED — OUT OF FENCE (SEPARATE PRODUCTION DEFECT INPUT).** Neither test nor a test-side factory is stale; `CiGateContractFactory` (`src/rust/runtime/forge-work/publication/src/ci_contract.rs:325-343, 416-442`) is **production `forge-work` code**, and the drift is between live production Rust and production SQL. No production Rust, SQL migrations, or test files for Item 2 were modified in this test-fence slice.

#### 2A. Active `forge-sdlc-jenkins-v4` contract drift (affects both `delivery_workers_scalar.rs:378-425` and `native_ci_v4.rs:75-88`)

- **Current / authoritative side:** **Production Rust (`PACKAGE=forge-clients`)**.
  - **Policy source of truth:** `src/rust/ci/forge-ci-common/resources/native_policy.yaml:34` defines `- { identity: system-node, package: forge-clients, features: node, lint: false }`, rendered at compile time into `forge_ci_common::native_policy::native_phases_for_scope` (`src/rust/ci/forge-ci-common/src/native_policy.rs:44-48, 199-202`).
  - **Live receipt producer:** `forge-ci` verifier executes `native_phases_for_scope` and emits `PACKAGE=forge-clients` at indices `17` (`system-node-test-compile`) and `39` (`system-node-tests`) (`src/rust/ci/forge-ci/src/verifier/host/phases.rs:27-33`, `src/rust/ci/forge-ci/src/verifier/host/lifecycle.rs:701`, `src/rust/ci/forge-ci/src/verifier/stage/emit.rs:93`).
  - **Live Rust verifiers / consumers:** `forge_ci_common::native_policy::verify_main_release_receipt` (`src/rust/ci/forge-ci-common/src/native_policy.rs:210-240`) requires `PACKAGE=forge-clients` at indices `17` and `39`, and is called in production by:
    - `forge-work` post-merge evidence validator (`src/rust/runtime/forge-work/publication/src/post_merge/evidence.rs:42`)
    - `forge-work` trusted delivery provider (`src/rust/runtime/forge-work/publication/src/trusted_delivery_provider/actions.rs:427`)
    - `forge-host` portal release actor (`src/rust/infrastructure/forge-host/src/portal_release_actor/actor/main_proof.rs:14`)
    - `forge-k8s` runtime release CI smoke workflow (`src/rust/infrastructure/forge-k8s/src/runtime_release/ci_smoke/workflow.rs:114`)
    - `CiGateContractFactory` / `CiGateContract::plan` (`src/rust/runtime/forge-work/publication/src/ci_contract.rs:325-343`) delegates v4 directly to `event_phases_for_profile` (`src/rust/runtime/forge-work/publication/src/ci_phases.rs:248-256`) -> `native_phases_for_scope`.
  - **Build/crate reality:** `forge-system` was removed in commit `b2fa6847a` (`refactor: remove the forge-system facade and point disk and node at forge-clients`); only `src/rust/kernel/forge-clients/Cargo.toml` exists. `Makefile:253` executes `PACKAGE=forge-clients FEATURES=node`, and `Makefile:10-17` only aliases historical `forge-terminal -> forge-local` and `forge-ide-web -> forge-portal-web` (there is **no** `forge-system` alias, so `PACKAGE=forge-system` cannot even execute).
- **Stale side:** **Production SQL verifier (`forge_agent._native_ci_v4_main_receipt_valid`)**.
  - Defined in immutable migration `src/resources/deploy/mission-control/sql/migrations/0056_native_ci_verifier.sql:3-13` (patched at index `1` by additive migration `0059_native_ci_v4_script_tests.sql:3-18`, hash-pinned by `management/verify-native-ci-v4.sql:8`, `management/verify-native-ci-v4-script-tests.sql:10`, and `forge-postgres/src/dao/tests/migration_chain.rs:139-236`).
  - Exhaustive 46-phase diff between `native_policy.yaml` and post-M59 `_native_ci_v4_main_receipt_valid` confirms **exact 2 diffs**: indices `17` (`system-node-test-compile`) and `39` (`system-node-tests`), where SQL still requires `PACKAGE=forge-system` in both `checks` (line 11) and `phase_results` (line 12).
  - **How drift occurred:** Commit `b2fa6847a` edited `0031`/`0056` in-place alongside `native_policy.yaml`; commit `2a633f93f` correctly restored immutable historical SQL migrations (`0028`, `0029`, `0031`, `0056`) to preserve M56/M59 `prosrc` SHA-256 hash chains, but did not add a follow-on additive SQL migration (analogous to `0059_native_ci_v4_script_tests.sql`) to advance `_native_ci_v4_main_receipt_valid` to `PACKAGE=forge-clients`.
  - **Live production impact:** `PostMergeWorker` (`src/rust/runtime/forge-work/publication/src/post_merge/worker.rs:249` + `evidence.rs:42`) validates live v4 receipts with `verify_main_release_receipt` (requiring `PACKAGE=forge-clients`) and then calls `forge_coding_reconciler_api.post_merge_finish` -> `forge_agent.delivery_main_receipt_valid` -> `_native_ci_v4_main_receipt_valid` (requiring `PACKAGE=forge-system`). No v4 main receipt can pass both live checks simultaneously.

#### 2B. Historical `forge-sdlc-jenkins-v2` and `forge-sdlc-jenkins-v3` drift (also hit by `native_ci_v4.rs:72-88`)

`native_ci_v4.rs:72-88` iterates over `["forge-sdlc-jenkins-v2", "forge-sdlc-jenkins-v3", "forge-sdlc-jenkins-v4"]` against `forge_agent.delivery_main_receipt_valid` (`0031_ci_stage_receipts.sql:10-19`, immutable and restored in `2a633f93f`):

- **`forge-sdlc-jenkins-v2`:** Production Rust (`src/rust/runtime/forge-work/publication/src/ci_contract.rs:102`, `src/rust/infrastructure/forge-host/src/portal_release_actor/config.rs:45`) emits `"src/resources/deploy/mission-control/backend-suites.py"` at index `2` (rewritten in `abf584438`), whereas immutable SQL (`0031_ci_stage_receipts.sql:17`, pinned by `migration_chain.rs:112-136`) requires the historical path `"deploy/mission-control/backend-suites.py"`.
- **`forge-sdlc-jenkins-v3`:** Production Rust (`src/rust/runtime/forge-work/publication/src/ci_phases.rs:46,215`, `src/rust/infrastructure/forge-host/src/portal_release_actor/v3_phases.json:235,539,611`) emits `PACKAGE=forge-clients` at indices `17` & `39` (rewritten in `b2fa6847a`) and `"src/resources/deploy/mission-control/backend-suites.py"` at index `45` (rewritten in `abf584438`), whereas immutable SQL (`0031_ci_stage_receipts.sql:17-18`) requires historical `PACKAGE=forge-system` and `"deploy/mission-control/backend-suites.py"`.
- **Which side is stale for retired v2/v3:** **Production Rust** (`ci_contract.rs`, `ci_phases.rs`, `portal_release_actor/config.rs`, `v3_phases.json`), because v2/v3 are retired historical profiles whose applied receipts and immutable SQL verifier (`0056_native_ci_verifier.sql:2`) preserve historical argv verbatim.

#### Recommended Follow-On Production Defect Slice (Out of Fence Here)

1. **Active v4 SQL alignment:** Add an additive migration (following `0059_native_ci_v4_script_tests.sql` + `management/verify-*.sql` + `migration_chain.rs` hash-chain update, leaving `0056` and `0059` immutable) updating `forge_agent._native_ci_v4_main_receipt_valid` indices `17` and `39` from `PACKAGE=forge-system` to `PACKAGE=forge-clients`.
2. **Historical v2/v3 Rust alignment:** Restore retired v2/v3 historical literals in `forge-work` (`ci_contract.rs:88,102`, `ci_phases.rs:46,215,228`) and `forge-host` (`portal_release_actor/config.rs:45`, `v3_phases.json:235,539,611`) to `deploy/mission-control/backend-suites.py` and `PACKAGE=forge-system` so historical v2/v3 receipt verification matches immutable `0031_ci_stage_receipts.sql`.

---

## Verification Gate Results (In-Pod)

- **PostgreSQL 16 availability check:**
  - Command: `ls -la /usr/lib/postgresql/16/bin/initdb`
  - Result: `No such file or directory`. **PG16 execution was NOT run in-pod**; live PG16 verification (`FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`) is host-gated by Muse after harvest.
- **Formatting:**
  - Command: `rustfmt --edition 2021 --check src/rust/runtime/forge-postgres/tests/kernel_slice2_dual_write.rs`
  - Result: exit `0`.
- **Default-features suite (`forge-postgres`):**
  - Command: `CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-pg16-tail cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres`
  - Result: exit `0` — **`232 passed; 0 failed; 0 ignored`**.
- **Test-support suite (`forge-postgres --features test-support`):**
  - Command: `CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-pg16-tail cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support`
  - Result: compiles clean (`0` errors, `0` warnings on `kernel_slice2_dual_write`), exit `0` — **`290 reported ok` (`229` executed & passed, `61` skipped for absent PG16 initdb, `0` failed, `0` ignored)**.
- **Clippy on modified test target:**
  - Command: `CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-pg16-tail cargo clippy --no-deps --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test kernel_slice2_dual_write`
  - Result: exit `0`, **`0` warnings** in `kernel_slice2_dual_write.rs` (5 pre-existing unrelated lib warnings in untouched `forge-postgres` lib files).
- **Build output cleanup:** Deleted `/workspace/tmp/target-agy-stage2-pg16-tail` and confirmed zero `target/` directories exist inside `/workspace/homelab`; preserved `CARGO_HOME=/workspace/coverage/cargo`.

---

Verdict: PASS (in-fence Item 1 test fixture repaired and in-pod gates green; Item 2 stopped and documented as out-of-fence production SQL-vs-Rust defect input; live PG16 verification host-gated by Muse after harvest)
