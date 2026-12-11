# Defect Round 3 — Item B Recovery Residuals (Codex confirm158) Results

- **Branch:** `feature/agy` (on top of `origin/main` at `cd7192f24f39afa2e8942cb65f88ca11658022e4` / `cd7192f24`)
- **Commits on `feature/agy`:**
  1. `d39d8274280c73aa1dccd6a289cf0844a4ae5357` (`d39d82742`) — `Fix Item B residual B1: run publish and review_finish dual-writes in RepeatableRead with 40001 retry`
  2. `56d1d4955ada6be4444982305ed310710990eeb4` (`56d1d4955`) — `Fix Item B residual B2: recover requeued mirrors with retained claim history and authoritative review holder`
  3. `021a3b74da24e1ec8e16704bddd951d1f2c940a3` (`021a3b74d`) — `Add PG16 integration tests for Item B residuals B1 and B2 (kernel_round3_postgres)`
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-agy-confirm-round3-01-tc7nc`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`
- **Migrations changed:** None (`git diff origin/main..HEAD -- src/resources/deploy/mission-control/sql/` is empty; no additive migration needed).
- **Publication state:** Three substantive commits landed locally on `feature/agy` (`d39d82742`..`021a3b74d`) on top of `origin/main` `cd7192f24`; working tree clean of tracked modifications; not pushed.

---

## 1. Per-Residual Adjudication, Failing-First / Passing-After Evidence & Fixes

### Residual B1 — Pre-clear expiry snapshot can be stale under concurrent renewal
- **Verdict:** **CONFIRMED+FIXED** (`d39d82742`, tests in `56d1d4955` and `021a3b74d`)
- **Defect confirmed on `origin/main` (`cd7192f24`):**
  - `WorkerApi::publish` (`src/rust/runtime/forge-postgres/src/dao/worker.rs`) and `PgReviewStore::review_finish` (`src/rust/runtime/forge-postgres/src/manager/strategies/worker/review_store.rs`) ran inside `DatabaseSession::in_tx` (`TransactionMode::Default` = `READ COMMITTED`).
  - Each read the pre-clear SQL lease expiry (`try_read_attempt_lease_expiry_tx` / `try_read_review_lease_expiry_tx`) in a plain `SELECT`, and only later called the legacy SQL function (`publish` -> `_lock_task_and_attempt`, or `review_finish` -> `FOR UPDATE` on `coding_tasks` and `coding_reviews`).
  - When a same-token renewal (`renew` / `review_renew`) committed between the plain read and the legacy `FOR UPDATE` lock, PostgreSQL `READ COMMITTED` re-read the renewed row for the legacy operation while `on_worker_publish` / `on_review_finish` built the recovered kernel lease from the stale pre-renewal timestamp.
- **Failing-before (RED on disposable worktree at `cd7192f24`) vs passing-after (GREEN on `021a3b74d`):**
  1. `dao::kernel_dual_write_round3_tests::round3_b1_publish_recovery_under_interleaved_renewal_writes_renewed_expiry`
     - **Before (`cd7192f24`):** **FAILED** — `B1: publish recovery claim must carry renewed SQL expiry (got=2026-12-11 17:24:05.111222 UTC, renewed=2026-12-11 17:25:05.333444 UTC, stale=2026-12-11 17:24:05.111222 UTC)`.
     - **After (`021a3b74d`):** **PASSED** — `RepeatableRead` triggers `40001` (`could not serialize access due to concurrent update`), retries in a fresh `RepeatableRead` snapshot, and writes the exact renewed SQL expiry (`renewed_sql_exp`) into the recovered kernel lease.
  2. `dao::kernel_dual_write_round3_tests::round3_b1_review_finish_recovery_under_interleaved_renewal_writes_renewed_expiry`
     - **Before (`cd7192f24`):** **FAILED** — `B1: review_finish recovery claim must carry renewed SQL expiry (got=2026-12-11 17:24:10.111333 UTC, renewed=2026-12-11 17:25:10.444555 UTC, stale=2026-12-11 17:24:10.111333 UTC)`.
     - **After (`021a3b74d`):** **PASSED** — retries cleanly on `40001` and writes the exact renewed SQL expiry into the recovered review kernel lease.
  3. PG16 integration test `tests/kernel_round3_postgres.rs::round3_b1_publish_and_review_finish_recovery_interleaved_renewal_on_pg16`:
     - Keeps `forge_kernel.sub_events` history intact (requeues heads without deleting rows), installs an `AFTER UPDATE` audit trigger (`public.round3_lease_audit`) to capture the exact `lease_expires_at` written during recovery before completion clears it, holds an uncommitted concurrent same-token `renew` / `review_renew`, waits via `pg_stat_activity` / `pg_blocking_pids` until `publish` / `review_finish` has completed its pre-clear read and blocked on the legacy `FOR UPDATE` lock, commits the renewal, and asserts the recovered kernel claim carries the exact renewed SQL expiry and holder.
     - Compiled and clippy-checked cleanly (`--features test-support --no-run`); live PG16 execution status in Section 3.
- **Fix summary:**
  - Added `DatabaseSession::in_repeatable_read_tx_retrying` in `src/rust/runtime/forge-postgres/src/dao/session.rs` (bounded to `MAX_SERIALIZATION_ATTEMPTS = 5`, retrying only `AdapterError::OutcomeConflict` carrying PostgreSQL's `40001` `"could not serialize access"` message).
  - Switched `WorkerApi::publish` (`src/rust/runtime/forge-postgres/src/dao/worker.rs`) and `PgReviewStore::review_finish` (`src/rust/runtime/forge-postgres/src/manager/strategies/worker/review_store.rs`) from `in_tx` to `in_repeatable_read_tx_retrying`.
  - Under PostgreSQL `REPEATABLE READ`, if a concurrent renewal commits after the pre-clear snapshot read, the subsequent `FOR UPDATE` inside `publish` (`_lock_task_and_attempt`) or `review_finish` aborts with SQLSTATE `40001`, rolling back and retrying under a fresh snapshot so the pre-clear read and the locked legacy row are guaranteed to come from the identical committed row version.

### Residual B2 — Retained claim event blocks recovery of a requeued mirror
- **Verdict:** **CONFIRMED+FIXED** (`56d1d4955`, PG16 test in `021a3b74d`)
- **Defect confirmed on `origin/main` (`cd7192f24`):**
  - Recovery paths (`on_worker_renew`, `on_worker_checkpoint`, `on_worker_publish`, `on_review_renew`, `on_review_finish`) called `PgKernelStore::claim_by_id_at_expiry_in_tx` with the original claim `idempotency_key` (`claim:{attempt_id}` / `review_claim:{lease_token}`).
  - When the original `stage.leased` event remained intact in `forge_kernel.sub_events` while the mirror head had been requeued to `queued`, `claim_by_id_at_expiry_in_tx` saw `claim_lease_still_active == false` and returned `KernelError::Conflict("claim ... is expired or superseded")`, aborting the dual-write transaction.
  - Furthermore, `on_review_renew` and `on_review_finish` fell back to `"reconciler"` when `job["worker_id"]` was absent (which is always true on real PG16 because `forge_coding_reconciler_api.review_claim` stores `p_worker_id` in `coding_reviews.worker_id` without returning it in the JSON payload), causing `claim_matches_event` to reject the recovery claim as a holder mismatch.
- **Failing-before (RED on disposable worktree at `cd7192f24`) vs passing-after (GREEN on `021a3b74d`):**
  1. `dao::kernel_dual_write_round3_tests::round3_b2_publish_recovery_succeeds_with_retained_claim_event_on_requeued_head`
     - **Before (`cd7192f24`):** **FAILED** — `OutcomeConflict("claim `claim:...` for orchestration `...` is expired or superseded")`.
     - **After (`021a3b74d`):** **PASSED** — verifies normal `claim_by_id_at_expiry_in_tx` still rejects the requeued head with retained claim event, foreign recovery claims (mismatched holder or token) still fail closed with `KernelError::Conflict`, and legitimate `WorkerApi::publish` recovery succeeds with rotated key `claim:{attempt_id}:recover:{last_seq}`, `causation_ids = [original_sub_event_id]`, exact SQL expiry, and final status `blocked`.
  2. `dao::kernel_dual_write_round3_tests::round3_b2_review_renew_and_finish_recovery_succeed_with_retained_claim_and_holder_rules`
     - **Before (`cd7192f24`):** **FAILED** — `StoreFailure { connection_class: false, message: "outcome conflict: claim idempotency_key `review_claim:...` already committed for a different event" }` (rejected due to `"reconciler"` holder fallback mismatch against original `"reconciler-r3"`).
     - **After (`021a3b74d`):** **PASSED** — verifies foreign review recovery holder still fails closed, and both `PgReviewStore::review_renew` and `PgReviewStore::review_finish` recover the requeued review head with intact claim history, authoritative holder `"reconciler-r3"` read from `coding_reviews.worker_id`, exact SQL expiries, and final status `succeeded`.
  3. PG16 integration test `tests/kernel_round3_postgres.rs::round3_b2_requeued_mirrors_with_retained_claim_history_recover_on_pg16`:
     - Retains all `forge_kernel.sub_events` rows across requeues (never deletes heads or events), drives `WorkerApi::publish`, `PgReviewStore::review_renew`, and a second-requeue `PgReviewStore::review_finish` to completion, and asserts exact `stage.leased` key progression (`claim:*` -> `claim:*:recover:*`; `review_claim:*` -> two rotated `:recover:*` events), matching holder `"reconciler-r3-b2"`, and exact audited SQL `lease_expires_at` values.
     - Compiled and clippy-checked cleanly (`--features test-support --no-run`); live PG16 execution status in Section 3.
- **Fix summary:**
  - Kept `PgKernelStore::claim_by_id_at_expiry_in_tx` strictly unchanged for normal claims (`on_worker_claim`, `on_review_claim`).
  - Added `PgKernelStore::recover_claim_by_id_at_expiry_in_tx` in `src/rust/runtime/forge-postgres/src/dao/kernel_store_mirror.rs`:
    - Still enforces `claim_matches_event(&spec, &existing)` (rejecting foreign queue, holder, lease_token, or event kind with `KernelError::Conflict`).
    - When a matching retained claim exists and the head is no longer actively leased, rotates `idempotency_key` to `{orig}:recover:{current.last_seq}` (clamped to the 128-char CHECK bound), derives a deterministic `sub_event_id` per `(correlation_id, orig_key, last_seq)`, links `causation_ids = [existing.sub_event_id]`, and commits the exact-expiry `AcquireLease` transition preserving full history.
  - Routed recovery call sites (`allow_recovery = true` in `ensure_coding_leased_tx`, `on_review_claim_inner`, and `on_review_finish`) to `recover_claim_by_id_at_expiry_in_tx` and seq-qualified pre-claim requeue keys so repeated recoveries cannot collide.
  - Added `ReviewLeaseSnapshot { lease_expires_at, worker_id }` (`try_read_review_lease_snapshot_tx`, `read_review_lease_snapshot_tx`) and `resolve_review_holder` in `src/rust/runtime/forge-postgres/src/dao/kernel_dual_write_review.rs` (wired through `PgReviewStore::review_finish` and `PgReviewStore::review_renew`), matching `build_review_claim_spec`'s exact `non_empty_actor` holder rules instead of hardcoding `"reconciler"`.

---

## 2. Executed Gates (Fresh on Final Cleaned HEAD `021a3b74d`, Toolchain `1.97.1`)

| Gate Command | Outcome | Details |
|---|---|---|
| `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --lib` | **PASSED** | `207 passed; 0 failed; 0 ignored` (0 failures, including all 4 new `round3_*` tests; the excepted pre-existing failure `model_route_proofs_reject_non_root_fixtures_cleanly_offline` did not occur) |
| `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib` | **PASSED** | `223 passed; 0 failed; 0 ignored` |
| `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features worker --lib` | **PASSED** | `455 passed; 0 failed; 0 ignored` |
| `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features publication --lib` | **PASSED** | `704 passed; 0 failed; 0 ignored` |
| `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test kernel_round2_visibility_postgres --test kernel_round2_postgres --test kernel_round3_postgres --test kernel_store_postgres --test kernel_slice2_dual_write --test schema_rollout --no-run` | **PASSED** | All 6 PG16 integration targets compiled cleanly with 0 errors/warnings |
| `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test kernel_round2_visibility_postgres --test kernel_round2_postgres --test kernel_round3_postgres` | **PASSED (gated)** | `2+2+2 passed` via `pg16_available()` guard (no live PG16 server in pod; see Section 3) |
| `cargo clippy --manifest-path src/rust/runtime/Cargo.toml --offline --locked --no-deps -p forge-postgres --features jetstream --lib --bin forge-event-relay` | **PASSED** | `0 warnings` in any touched/added file (1 pre-existing warning on `origin/main` in untouched `dao/workspace_jobs.rs:316`) |
| `cargo clippy --manifest-path src/rust/runtime/Cargo.toml --offline --locked --no-deps -p forge-postgres --features test-support --test kernel_round2_visibility_postgres --test kernel_round2_postgres --test kernel_round3_postgres --test kernel_store_postgres --test kernel_slice2_dual_write --test schema_rollout` | **PASSED** | `0 warnings` in all 6 PG16 test targets |
| `cargo clippy --manifest-path src/rust/runtime/Cargo.toml --offline --locked --no-deps -p forge-postgres --lib --tests` | **PASSED** | `0 warnings` in all touched/added unit test files (`kernel_dual_write_round3_double.rs`, `kernel_dual_write_round3_tests.rs`, `kernel_dual_write_confirm_tests.rs`, `kernel_slice2_regression_tests.rs`) |
| `rustfmt --edition 2021 --check` on all 13 changed `.rs` files | **PASSED** | Clean |
| `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers /workspace/homelab/src/rust` | **PASSED** | `Core layer check: 0 error(s)` |
| `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec /workspace/homelab/src/rust` | **PASSED** | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- rust-ast /workspace/homelab/src/rust --max-lines 999` | **PASSED** | `0 file(s) over limit` (all production files <= 606 lines; `tests/kernel_round3_postgres.rs` is 791 lines) |
| `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- audit-postgres-connections /workspace/homelab/src/rust` | **PASSED** | `PostgreSQL connection audit: 1 site(s)` (`io_client/strategies/connection.rs:7`) |
| `git diff origin/main..HEAD -- src/resources/deploy/mission-control/sql/` | **PASSED** | Empty (zero SQL/migration changes; `schema_rollout` unaffected) |

---

## 3. Live PG16 Execution Status & Substitute Evidence

- **Live PG16 Status:** **UNAVAILABLE IN THIS POD** — PostgreSQL 16 server binaries (`/usr/lib/postgresql/16/bin/initdb`, `postgres`, `pg_ctl`) are not installed in this agent pod image (`forge-agy-confirm-round3-01-tc7nc`), so `pg16_available()` returns `false` and `DisposablePostgresCluster::start()` cannot run locally.
- **Substitute & Verified Evidence:**
  1. **Offline stateful-SQL / DAO suite (`forge-postgres --lib`, `207 passed; 0 failed`):** `src/rust/runtime/forge-postgres/src/dao/kernel_dual_write_round3_double.rs` + `kernel_dual_write_round3_tests.rs` execute through the real `WorkerApi::publish`, `PgReviewStore::review_renew`, `PgReviewStore::review_finish`, `on_worker_claim`, `on_review_claim`, `PgKernelStore::claim_by_id_at_expiry_in_tx`, and `PgKernelStore::recover_claim_by_id_at_expiry_in_tx` paths, modeling `RepeatableRead` `40001` aborts on concurrent renewal, retained `sub_events` history, and exact `lease_expiry_writes` timestamp assertions — all 4 tests verified RED on `cd7192f24` and GREEN on `021a3b74d`.
  2. **Real PG16 integration target (`tests/kernel_round3_postgres.rs`) authored, SQL/lock/grant/RLS/CHECK-audited against migrations `0010`, `0015`, `0016`, `0036`, `0054`, and `0083`–`0086`, and compile- & clippy-verified (`--features test-support`):**
     - `round3_b1_publish_and_review_finish_recovery_interleaved_renewal_on_pg16`
     - `round3_b2_requeued_mirrors_with_retained_claim_history_recover_on_pg16`
     - Run `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test kernel_round2_visibility_postgres --test kernel_round3_postgres` with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1` in the sanctioned disposable-PG16 environment to capture live PG16 execution receipts.

Verdict: GREEN
