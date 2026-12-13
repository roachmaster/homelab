# Q15 Results — Mechanical WorkState Queue & Claiming (v2, Migration 0091)

- **Slice:** `Q15` — Mechanical `WorkState` queue on top of migration `0090`'s LOCKED 7-state `WorkState` enum (`queued`, `in_progress`, `stage1_verify`, `stage2_main`, `stage3_rc`, `stage4_qa`, `done`), owning additive migration `0091_work_queue_claiming.sql`.
- **Run timestamp (UTC):** `2026-12-13T13:20:11Z`
- **Pod / Hostname:** `forge-agy-q15-workstate-queue-04-22dtn` (`uid=1000 gid=1000 groups=1000`)
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`
- **Base revision (`origin/main`):** `39e11554a444d9b914fd52f547dfde89fd54223e` (`Align Forge documentation with the Rust workspaces`)
- **Branch:** `feature/agy`
- **Substantive commits (`origin/main..HEAD`, oldest to newest):**
  1. `4ab63fd96` — `Q15: add migration 0091 mechanical WorkState queue schema and M59 RLS/ACL verification`
  2. `0ed4f64fa` — `Q15: implement forge-work mechanical WorkState queue service, aging, and memory double`
  3. `bad7a6f56` — `Q15: add PgWorkQueueStore SKIP LOCKED claiming, registrar, and schema_rollout head 91`
- **Publication / live DB state:** Committed locally on `feature/agy`; NOT pushed, NOT merged, NOT applied to live PostgreSQL (Muse applies `0091` live after host gate and merge).
- **Build output cleanup:** Deleted `/workspace/tmp/target-agy-q15` and `/workspace/tmp/target-agy-q15-kernel`; verified zero `target/` directories exist anywhere under `/workspace/homelab`; preserved shared `CARGO_HOME` (`/workspace/coverage/cargo`).

---

## 1. Fence & Migrations `0001`–`0090` Byte-Immutability

- **Changed files (`git diff --name-status origin/main..HEAD` — 21 files, strictly inside the Q15 v2 fence):**
  - SQL & rollout verification (5 files):
    - `A src/resources/deploy/mission-control/sql/migrations/0091_work_queue_claiming.sql`
    - `M src/resources/deploy/mission-control/sql/apply.sql`
    - `M src/resources/deploy/mission-control/sql/management/grant-runner.sql`
    - `M src/resources/deploy/mission-control/sql/management/verify.sql`
    - `A src/resources/deploy/mission-control/sql/management/verify-work-queue-claiming.sql`
  - `forge-work` mechanical queue capability, in-memory double, registrar & tests (8 files):
    - `M src/rust/runtime/forge-work/src/lib.rs`
    - `A src/rust/runtime/forge-work/src/work_queue/mod.rs`
    - `A src/rust/runtime/forge-work/src/work_queue/types.rs`
    - `A src/rust/runtime/forge-work/src/work_queue/port.rs`
    - `A src/rust/runtime/forge-work/src/work_queue/service.rs`
    - `A src/rust/runtime/forge-work/src/work_queue/boot.rs`
    - `A src/rust/runtime/forge-work/src/work_queue/memory.rs`
    - `A src/rust/runtime/forge-work/src/work_queue/tests.rs`
  - `forge-postgres` adapter, registrar, scripted tests & `schema_rollout` head 91 (8 files):
    - `M src/rust/runtime/forge-postgres/src/lib.rs`
    - `M src/rust/runtime/forge-postgres/src/boot/mod.rs`
    - `A src/rust/runtime/forge-postgres/src/boot/work_queue.rs`
    - `M src/rust/runtime/forge-postgres/src/dao/mod.rs`
    - `A src/rust/runtime/forge-postgres/src/dao/work_queue.rs`
    - `A src/rust/runtime/forge-postgres/src/dao/work_queue_rows.rs`
    - `A src/rust/runtime/forge-postgres/src/dao/work_queue_tests.rs`
    - `M src/rust/runtime/forge-postgres/tests/schema_rollout.rs`
- **Migrations `0001`–`0090` byte-immutability proof:**
  - `git diff --stat origin/main..HEAD -- src/resources/deploy/mission-control/sql/migrations/00[0-8][0-9]_* src/resources/deploy/mission-control/sql/migrations/0090_*`: empty (`0` bytes changed).
  - Composite SHA-256 across all 90 historical migration files (`ls src/resources/deploy/mission-control/sql/migrations/00*.sql | grep -v 0091 | xargs sha256sum | sha256sum`): `22d40e02e5b7054e55df2e1907996d693b8b265801e688b8610925f606422190`.

---

## 2. Migration `0091` Object Inventory (`0091_work_queue_claiming.sql`)

Registered as `(91, 'work_queue_claiming')` in `src/resources/deploy/mission-control/sql/apply.sql`, mirrored in `management/grant-runner.sql`, and verified read-only by `management/verify-work-queue-claiming.sql` (included from `management/verify.sql`).

### 2.1 New Table
- **`forge_kernel.project_claim_sequences`** (per-project monotonic virtual-round claim counter):
  - `owner_id text NOT NULL CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128 AND pg_catalog.btrim(owner_id) <> '')`
  - `project_alias text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$')`
  - `visibility_boundary text NOT NULL DEFAULT 'internal' CHECK (visibility_boundary IN ('internal', 'external'))`
  - `claim_seq bigint NOT NULL DEFAULT 0 CONSTRAINT project_claim_sequences_claim_seq_check CHECK (claim_seq >= 0)`
  - `updated_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()`
  - `PRIMARY KEY (owner_id, project_alias)`

### 2.2 Additive Columns & Constraints on `forge_kernel.work_items`
- Columns added (11):
  - `base_rank integer NOT NULL DEFAULT 100` (`work_items_base_rank_check`: `BETWEEN -1000000 AND 1000000`)
  - `enqueued_at_claim_seq bigint NOT NULL DEFAULT 0` (`work_items_enqueued_at_claim_seq_check`: `>= 0`)
  - `required_capability text NOT NULL DEFAULT 'coding.task.execute'` (`work_items_required_capability_check`: `~ '^[a-z][a-z0-9_.:/-]{1,95}$'`)
  - `claimed_by text` (`work_items_claimed_by_fkey`: `REFERENCES forge_kernel.principals (principal_id)`)
  - `claimed_at timestamptz`
  - `lease_token uuid`
  - `lease_expires_at timestamptz`
  - `touched_files text[] NOT NULL DEFAULT ARRAY[]::text[]` (`work_items_touched_files_shape_check`: empty or 1-D array with `cardinality <= 512`)
  - `intake_kind text` (`work_items_intake_kind_check`: `NULL` or in `('work.backlog.enqueue@1', 'drive.packet.settle@1')`)
  - `idempotency_key text` (`work_items_idempotency_key_check`: `NULL` or `~ '^[A-Za-z0-9_.:/-]{1,128}$'`)
  - `version bigint NOT NULL DEFAULT 1` (`work_items_version_check`: `>= 1`)
- Table-level CHECK constraints added (3):
  - `work_items_claim_fields_paired_check`: `(claimed_by IS NULL) = (claimed_at IS NULL) AND (lease_token IS NULL) = (lease_expires_at IS NULL) AND (lease_token IS NULL OR claimed_by IS NOT NULL)`
  - `work_items_claim_lease_interval_check`: `lease_expires_at IS NULL OR claimed_at IS NULL OR lease_expires_at >= claimed_at`
  - `work_items_queued_unclaimed_check`: `work_state <> 'queued' OR (claimed_by IS NULL AND claimed_at IS NULL AND lease_token IS NULL AND lease_expires_at IS NULL)`

### 2.3 New Indexes on `forge_kernel.work_items`
- `work_items_queued_claimable_idx`: partial B-tree on `(owner_id, project_alias, required_capability, base_rank ASC, enqueued_at_claim_seq ASC, created_at ASC, work_item_id ASC) WHERE work_state = 'queued'`
- `work_items_touched_files_gin_idx`: partial GIN on `(touched_files) WHERE touched_files <> ARRAY[]::text[]`
- `work_items_owner_project_idempotency_uidx`: partial UNIQUE B-tree on `(owner_id, project_alias, idempotency_key) WHERE idempotency_key IS NOT NULL`
- `work_items_in_progress_lease_idx`: partial B-tree on `(owner_id, project_alias, lease_expires_at, work_item_id) WHERE work_state = 'in_progress' AND lease_expires_at IS NOT NULL`

### 2.4 M59 ACL & Fail-Closed RLS Guard
- `ALTER TABLE forge_kernel.project_claim_sequences ENABLE ROW LEVEL SECURITY;`
- `ALTER TABLE forge_kernel.project_claim_sequences FORCE ROW LEVEL SECURITY;`
- Policy `project_claim_sequences_boundary_isolation` (`USING` + `WITH CHECK`) enforcing `owner_id = pg_catalog.current_setting('forge.kernel_owner', true)` and `forge.kernel_boundary = 'internal'` or `('external' AND visibility_boundary = 'external')`.
- Explicit `REVOKE ALL ON TABLE forge_kernel.project_claim_sequences FROM PUBLIC;` plus conditional `DO $acl$` revoking `ALL` from `muse_events` and `homelab_mcp` when those roles exist (and reinforced in `grant-runner.sql`).
- Least-privilege runtime grants: `SELECT, INSERT, UPDATE` (no `DELETE`/`TRUNCATE`) for `forge_agent`, `forge_coding_worker`, `forge_coding_reconciler`, `forge_pg_proxy`; `SELECT`-only for `forge_event_relay`.
- Verified read-only by `management/verify-work-queue-claiming.sql` (checks relation ownership, `relrowsecurity` AND `relforcerowsecurity`, `polqual` + `polwithcheck` policy predicates, zero `PUBLIC`/`muse_events`/`homelab_mcp` grants, all columns/constraints/indexes, and least-privilege runtime grants).

---

## 3. Canonical Claim SQL (`forge_postgres::CLAIM_NEXT_WORK_ITEM_SQL`)

Executed inside a transaction scoped with `set_config('forge.kernel_owner', $owner, true)` and `set_config('forge.kernel_boundary', $boundary, true)` after reading `current_claim_seq` from `forge_kernel.project_claim_sequences`:

```sql
SELECT wi.work_item_id,
       wi.version,
       (wi.base_rank::bigint - (GREATEST(0::bigint, $3::bigint - wi.enqueued_at_claim_seq) / 3)) AS dynamic_rank
  FROM forge_kernel.work_items wi
 WHERE wi.owner_id = $1
   AND wi.project_alias = $2
   AND wi.work_state = 'queued'
   AND EXISTS (
       SELECT 1
         FROM forge_kernel.principals p
         JOIN forge_kernel.capability_grants g
           ON g.principal_id = p.principal_id
        WHERE p.principal_id = $4
          AND p.owner_id = $1
          AND p.active = true
          AND g.owner_id = $1
          AND g.project_alias = $2
          AND g.capability = wi.required_capability
          AND g.revoked_at IS NULL
          AND (g.expires_at IS NULL OR g.expires_at > $5)
          AND ($6 = 'internal' OR (p.visibility_boundary = 'external' AND g.visibility_boundary = 'external'))
   )
   AND NOT EXISTS (
       SELECT 1
         FROM forge_kernel.work_dependency_satisfaction_v dep
        WHERE dep.owner_id = wi.owner_id
          AND dep.project_alias = wi.project_alias
          AND dep.work_item_id = wi.work_item_id
          AND NOT dep.satisfied
   )
   AND NOT EXISTS (
       SELECT 1
         FROM forge_kernel.transition_block_decisions tbd
        WHERE tbd.owner_id = wi.owner_id
          AND tbd.project_alias = wi.project_alias
          AND tbd.work_item_id = wi.work_item_id
          AND tbd.resolved_at IS NULL
   )
 ORDER BY (wi.base_rank::bigint - (GREATEST(0::bigint, $3::bigint - wi.enqueued_at_claim_seq) / 3)) ASC,
          wi.enqueued_at_claim_seq ASC,
          wi.created_at ASC,
          wi.work_item_id ASC
 LIMIT 1
 FOR UPDATE OF wi SKIP LOCKED
```

When a row is locked and returned, the same transaction executes:
1. CAS `UPDATE forge_kernel.work_items SET work_state = 'in_progress', claimed_by = $3, claimed_at = $4, lease_token = $5, lease_expires_at = $6, state_entered_at = $4, updated_at = $4, version = version + 1 WHERE work_item_id = $1 AND version = $2 AND work_state = 'queued' RETURNING ...`
2. Atomic `UPDATE forge_kernel.project_claim_sequences SET claim_seq = claim_seq + 1, updated_at = $3 WHERE owner_id = $1 AND project_alias = $2 RETURNING claim_seq` (skipped whenever `CLAIM_NEXT_WORK_ITEM_SQL` returns 0 rows).

Intake (`work.backlog.enqueue@1` and `drive.packet.settle@1`) stamps `enqueued_at_claim_seq` from `project_claim_sequences.claim_seq` and inserts `'merged'`-fact edges via:
```sql
INSERT INTO forge_kernel.work_dependencies (
    owner_id, project_alias, visibility_boundary,
    work_item_id, depends_on_work_item_id, required_stage_fact, created_at
)
SELECT $1, $2, $3, $4, existing.work_item_id, 'merged', $6
  FROM forge_kernel.work_items existing
 WHERE existing.owner_id = $1
   AND existing.project_alias = $2
   AND existing.work_item_id <> $4
   AND existing.work_state <> 'done'
   AND existing.touched_files && $5
   AND NOT EXISTS (
       SELECT 1
         FROM forge_kernel.stage_facts sf
        WHERE sf.owner_id = existing.owner_id
          AND sf.project_alias = existing.project_alias
          AND sf.candidate_tree_sha = existing.candidate_tree_sha
          AND sf.stage_fact = 'merged'
   )
 ORDER BY existing.created_at ASC, existing.work_item_id ASC
ON CONFLICT (work_item_id, depends_on_work_item_id) DO NOTHING
RETURNING depends_on_work_item_id
```

---

## 4. Verification Record (Final Committed Tree `bad7a6f56`)

| Gate / Check | Command | Exit | Exact Result |
| --- | --- | --- | --- |
| `forge-work` full suite (`--features publication --no-fail-fast`) | `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q15 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked --no-fail-fast -p forge-work --features publication` | `0` | **758 passed** (758 executed, `0` skipped, `0` failed, `0` ignored across 20 test binaries/doctests; includes all **8** `work_queue::tests::*` tests) |
| `forge-postgres` full suite (`--all-features --no-fail-fast`) | `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q15 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked --no-fail-fast -p forge-postgres --all-features` | `0` | **290 reported ok**: **229 executed & passed**, **61 skipped** (disposable PG16 unavailable in pod — enumerated in §5), `0` failed, `0` ignored across 27 test binaries/doctests; includes **8** `work_queue` unit/boot tests and **2** offline `schema_rollout` contract + fail-first mutation tests executed |
| `forge-clients` full suite (`--all-features --no-fail-fast`) | `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q15-kernel cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked --no-fail-fast -p forge-clients --all-features` | `0` | **130 passed**, `0` failed, **1 ignored** (pre-existing root-runner test — named in §5) across 26 test binaries/doctests |
| Pod PG16 fail-closed probe (`FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`) | `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q15 FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test schema_rollout migration_0091_upgrades_from_0090_and_enforces_work_queue_invariants -- --nocapture` | `101` | Fail-closed panic: `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 requires PostgreSQL 16 initdb under /usr/lib/postgresql/16/bin` (confirms pod lacks PG16 server binaries; only `libpq5`/`libpq-dev` are installed) |
| Clippy (Q15 modules & `schema_rollout`) | `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q15 cargo clippy --no-deps --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features publication -p forge-postgres --features test-support --tests --lib` | `0` | `0` warnings / `0` errors across all Q15 files and `schema_rollout.rs` |
| Rustfmt (`--edition 2021 --check`) | `/usr/local/rustup/toolchains/1.97.1-x86_64-unknown-linux-gnu/bin/rustfmt --edition 2021 --check <all 17 Q15 Rust files>` | `0` | Clean |
| Static SQL syntax/balance check | Python paren/quote/dollar-tag audit on `0091_work_queue_claiming.sql` (176 lines) and `verify-work-queue-claiming.sql` (208 lines) | `0` | Clean (balanced parens, quotes, and dollar-quote tags) |
| Diff hygiene & `0001`–`0090` immutability | `git diff --check origin/main..HEAD` + `git diff --stat origin/main..HEAD -- src/resources/deploy/mission-control/sql/migrations/00[0-8][0-9]_* src/resources/deploy/mission-control/sql/migrations/0090_*` | `0` | Clean (`0` whitespace issues; `0` bytes changed in migrations `0001`–`0090`) |

### Behavioral Coverage Verified in Pod
- **Locked 7-state `WorkState`:** `forge_work::work_queue::tests::locked_work_state_enum_rejects_superseded_and_gate_states` rejects `backlog`, `ready`, `waiting_authorization`, `authorization_gate`, `blocked`, `merged`.
- **Virtual-round aging at exact round-3 boundary:** `aging_arithmetic_drops_rank_exactly_every_three_claim_rounds` + `pg_work_queue_claim_uses_pure_sql_aging_and_skip_locked_and_increments_claim_seq`.
- **`FOR UPDATE SKIP LOCKED` under contention:** `skip_locked_claiming_under_contention_skips_locked_rows_and_never_double_claims` (explicit row-lock skip + 4-thread concurrent contention over 24 items) + `pg_work_queue_claim_uses_pure_sql_aging_and_skip_locked_and_increments_claim_seq`.
- **Capability mismatch / inactive / revoked / expired grants never claim:** `capability_mismatch_inactive_revoked_and_expired_grants_never_claim` + `pg_work_queue_claim_returns_none_without_incrementing_claim_seq_when_unmatched`.
- **`touched_files` overlap auto-dependencies (`'merged'`) & disjoint zero-edges + both intake kinds (`work.backlog.enqueue@1`, `drive.packet.settle@1`):** `touched_files_intersection_inserts_merged_dependencies_and_non_intersect_inserts_none` + `pg_work_queue_enqueue_stamps_claim_seq_and_inserts_touched_files_merged_dependencies` + `pg_work_queue_packet_settle_intake_stamps_claim_seq_and_derives_overlap_edges`.
- **Stage-fact gating & atomic terminal closure with `settled_at`:** `stage_advancement_requires_stage_facts_and_terminal_writes_are_atomic_with_settled_at` + `pg_work_queue_advance_stage_rejects_missing_stage_fact_and_rolls_back` + `pg_work_queue_terminal_settle_writes_outcome_and_settled_at_atomically`.
- **Authorization-gate `TransitionBlockDecision` without changing `work_state`:** `authorization_gate_opens_decision_without_changing_work_state_and_preserves_pipeline_position` + `pg_work_queue_open_authorization_gate_never_updates_work_items`.
- **Effect-free `PreparedGroup` registrar & fail-first M0091 SQL/M59 guards:** `prepared_group_registration_freezes_and_enforces_binding_requirements` + `register_work_queue_store_composes_with_forge_work_service_without_io` + `migration_0091_offline_rollout_contract_and_fail_first_mutations` (proving removal of `FORCE RLS`, `ENABLE RLS`, `PUBLIC` revoke, `muse_events`/`homelab_mcp` revokes, partial `WHERE work_state = 'queued'` index, or `touched_files` column fails).

---

## 5. Tests That Did Not Run in This Pod (Explicit Disclosure & Host Gate)

PostgreSQL 16 server binaries (`/usr/lib/postgresql/16/bin/{initdb,postgres,pg_ctl,psql}`) are **not installed** in this pod image (only `libpq5`/`libpq-dev` are present). A silent skip is **not** a live PG16 pass; every test that did not execute is listed below so Muse can run the host PG16 gate:

### 5.1 `schema_rollout.rs` Live PG16 Tests (5 skipped in pod; compiled cleanly, awaiting host PG16 gate)
1. `preflight_rolls_back_and_concurrent_migration_runners_share_one_committed_history` (updated to assert head `>= 91`, migration `91`, and `ENABLE + FORCE RLS` on `project_claim_sequences`)
2. `migration_0082_drops_stale_tables_from_scratch_and_idempotently`
3. `live_m59_with_muse_events_and_m55_upgrades_cleanly_through_head_and_verifies` (updated to assert head `>= 91` and zero `PUBLIC`/`muse_events`/`homelab_mcp` grants on `project_claim_sequences`)
4. `migration_0090_upgrades_from_0089_and_enforces_sdlc_febok_invariants`
5. `migration_0091_upgrades_from_0090_and_enforces_work_queue_invariants` (seeds through 0090, upgrades to 0091 twice, exercises negative CHECK/FK SQLSTATEs, live `PgWorkQueueStore` intake/overlap/`SKIP LOCKED`/capability mismatch/round-3 virtual aging/`drive.packet.settle@1`/stage-fact gating/`authorization_gate`/atomic terminal closure, and `FORCE RLS` as `forge_agent_owner`)

### 5.2 Other `forge-postgres` Disposable-PG16 Tests Skipped in Pod (56 tests across 27 files)
- `forge-postgres` `--lib` (13 skipped): `runner_author_options.rs` (1), `runner_repair.rs` (2), `runner_workflow_transition.rs` (3), `branch_guardian_tests.rs` (1), `jetstream_outbox.rs` (4), `delivery_workers_adapter_scalar.rs` (1), `task/proxy/tests/integration.rs` (1).
- `forge-postgres` integration tests (43 skipped): `admin_postgres.rs` (1), `branch_guardian_postgres.rs` (2), `branch_published_kernel_postgres.rs` (3), `crud_postgres.rs` (1), `defect_dlq_postgres.rs` (1), `delivery_workers_scalar.rs` (7), `drive_packet_slice_a.rs` (1), `drive_packet_slice_b.rs` (1), `external_delivery.rs` (1), `kernel_round2_postgres.rs` (2), `kernel_round2_visibility_postgres.rs` (2), `kernel_round3_postgres.rs` (2), `kernel_slice2_dual_write.rs` (2), `kernel_store_postgres.rs` (4), `main_merge_admission.rs` (7), `native_ci_v4.rs` (2), `pg_fixture_smoke.rs` (1), `rc_external_sql_and_saga.rs` (1), `workspace.rs` (1), `workspace_sync.rs` (1).

### 5.3 `forge-clients` Ignored Test (1 pre-existing `#[ignore]`)
- `fs::tests::system::protected_publish::concurrent_publication_leaves_one_complete_protected_report` (`ignored, requires a root runner and a protected TMPDIR`; pod runs non-root `uid=1000`).

### 5.4 Host PG16 Gate Command for Muse
```bash
FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test \
  --manifest-path src/rust/runtime/Cargo.toml --offline --locked \
  -p forge-postgres --features test-support --test schema_rollout -- --nocapture
```

---

## 6. Remaining `0090`/`0091` Gaps vs SDLC Spec (Defect Inputs, Not Blockers)

1. **Expired-lease reclamation loop:** Migration `0091` creates `work_items_in_progress_lease_idx` on `(owner_id, project_alias, lease_expires_at, work_item_id) WHERE work_state = 'in_progress' AND lease_expires_at IS NOT NULL`, but the periodic reconciler sweep that returns expired `in_progress` leases to `queued` (or opens a `stage_failure` decision) is not yet wired into a background worker.
2. **Direct PostgreSQL role grants for `forge_gpu_worker`:** Matching `0090` (byte-untouched), `0091` grants `SELECT, INSERT, UPDATE` on `project_claim_sequences` to `forge_agent`, `forge_coding_worker`, `forge_coding_reconciler`, and `forge_pg_proxy`. If `forge_gpu_worker` claims directly as a PostgreSQL role (instead of via `forge_pg_proxy`), a follow-up grant migration will need to add `forge_gpu_worker` across `0090` + `0091` queue relations.
3. **`FORCE ROW LEVEL SECURITY` asymmetry between `0090` and `0091`:** `0091` enables both `ENABLE ROW LEVEL SECURITY` and `FORCE ROW LEVEL SECURITY` on `project_claim_sequences`, whereas `0090` tables (byte-untouched by rule) only set `ENABLE ROW LEVEL SECURITY`. A future hardening migration can add `FORCE ROW LEVEL SECURITY` to `0090` base tables if table-owner sessions ever query them directly.
4. **Mixed-boundary claiming on a single `(owner_id, project_alias)`:** `project_claim_sequences` keys on `(owner_id, project_alias)` with one `visibility_boundary` column (`DEFAULT 'internal'`), so under fail-closed RLS an `'external'` session cannot read an `'internal'` project's counter row. If one project ever mixes internal and external workers simultaneously on the same queue, either the project's counter row must be initialized `'external'` or the sequence key must include `visibility_boundary`.
5. **Front-door ingress & JetStream consumer wiring:** `WorkQueueService` and `PgWorkQueueStore` expose effect-free `PreparedGroup` registrars (`WORK_QUEUE_SERVICE_BINDING` / `WORK_QUEUE_STORE_BINDING`), and `intake_from_drive_packet_settled()` bridges `DrivePacketSettled` directly; binding live HTTP/JetStream dispatch routes for `work.backlog.enqueue@1` and `drive.packet.settle@1` at the host composition root remains a follow-up integration slice.

---

Verdict: PASS
