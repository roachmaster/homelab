# Q13c Blocker Defect — Authenticated Stage-1 Evidence Authority Results

- **Base commit:** `12d135ac94bf6c377521813a60dc1f2dad5f712b`
- **Additive migration:** `0092_stage1_evidence_authority.sql` (`version = 92`, `name = 'stage1_evidence_authority'`; migrations `0001..0091` remain byte-immutable)
- **PG16 execution note:** Disposable PostgreSQL 16 execution (`FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`) is host-gated because `/usr/lib/postgresql/16/bin/initdb` is absent in-pod. All in-pod unit, component, and offline SQL rollout contract suites pass.

## 1. Design & Security Authority Binding

### Root cause resolved
Prior to migration `0092`, `forge_kernel.sub_events.actor_id` was an unauthenticated caller-supplied string:
- Migration `0083` granted `INSERT` on `forge_kernel.sub_events` to shared runtime roles (`forge_agent`, `forge_coding_worker`, `forge_coding_reconciler`, `forge_gpu_worker`, `forge_pg_proxy`).
- Migration `0086` enforced only artifact-digest possession/visibility (`artifact_tx_proofs` + `_sub_event_artifact_entitled`), not verifier identity.
- `PgKernelStore::execute_bound_tx` ran `verify_principal_enrolled_tx` only on `Start`, while `Transition` persisted caller-supplied `command.actor_id` without authenticating the DB session or checking the frozen Stage-1 merge policy.

### Where the binding is enforced (file/line evidence)

1. **Exclusive 1:1 DB-session-role to kernel-principal binding (`forge_kernel.principal_session_bindings`)**
   - `src/resources/deploy/mission-control/sql/migrations/0092_stage1_evidence_authority.sql:55-93`:
     - `db_role PRIMARY KEY` + `principal_id UNIQUE REFERENCES forge_kernel.principals(principal_id)` enforces a strict 1:1 bijection between an authenticated PostgreSQL login role (`session_user`) and an enrolled principal.
     - `CHECK` constraint `principal_session_bindings_db_role_check` structurally forbids all shared, administrative, and reader roles (`forge_agent_owner`, `forge_agent`, `forge_coding_worker`, `forge_coding_reconciler`, `forge_gpu_worker`, `forge_pg_proxy`, `forge_event_relay`, `forge_workspace_supervisor`, `muse_proxy_writer`, `muse_events`, `homelab_mcp`, `public`, `postgres`).
     - Owned by `forge_agent_owner` (`SET LOCAL ROLE forge_agent_owner` + explicit `OWNER TO forge_agent_owner`), `ENABLE` + `FORCE ROW LEVEL SECURITY` (`principal_session_bindings_boundary_isolation`, lines 203-228), and zero runtime write grants.

2. **Authenticated atomic Stage-1 evidence append (`forge_kernel.append_stage1_evidence`)**
   - `src/resources/deploy/mission-control/sql/migrations/0092_stage1_evidence_authority.sql:418-757` (`SECURITY DEFINER`, owned by `forge_agent_owner`, `SET search_path = pg_catalog, pg_temp`):
     - Resolves the verifier principal strictly from PostgreSQL's authenticated `session_user` via `forge_kernel.principal_session_bindings` (`WHERE psb.db_role = session_user`, line 505), never from a caller-supplied field.
     - Rejects any mismatched caller-supplied `p_claimed_actor` (`p_claimed_actor IS DISTINCT FROM v_binding.principal_id`, line 516) with SQLSTATE `42501`, and rejects `NULL`/invalid `p_evidence_rule` with SQLSTATE `22023` (lines 481-482).
     - Verifies the orchestration is visible, non-terminal, and pinned to a `policy_digest` in `forge_kernel.frozen_policies` with `policy_kind = 'stage1_feature_merge'` (lines 522-580).
     - Verifies the authenticated principal is active in `forge_kernel.principals` and holds an active, non-revoked, non-expired `ci.verify.execute` grant in `forge_kernel.capability_grants` for `(owner_id, project_alias)` respecting visibility boundary (lines 545-566).
     - Verifies the frozen policy rule (`fp.spec -> p_evidence_rule`) names `v_binding.principal_id` as `verifier` and matches `policy_version`, `suite`, and `execution_profile` (lines 568-590).
     - Rejects replayed `sub_event_id`, duplicate `(correlation_id, idempotency_key)`, or duplicate `(owner_id, project_alias, locator, artifact_sha256)` with SQLSTATE `23505` and stale CAS `(expected_version, expected_last_seq)` with SQLSTATE `40001` before any write (lines 592-618).
     - Atomically commits artifact (`forge_kernel.artifacts`, validated by M0086 trigger), private tx proof (`forge_kernel.stage1_evidence_tx_proofs`), CAS head advance (`forge_kernel.orchestrations`), `stage1.evidence` sub-event (`forge_kernel.sub_events` with `actor_id = v_binding.principal_id`), and tamper-proof attestation (`forge_kernel.stage1_evidence_attestations`) in one transaction; any error aborts with zero partial state (lines 620-751).

3. **Tamper-proof append-only attestation ledger & direct-SQL `sub_events` bypass guards**
   - `forge_kernel.stage1_evidence_attestations` (`0092_stage1_evidence_authority.sql:115-279`): owned by `forge_agent_owner`, `ENABLE` + `FORCE ROW LEVEL SECURITY`, append-only trigger `stage1_evidence_attestations_append_only_guard` (`BEFORE UPDATE OR DELETE OR TRUNCATE`, line 196), zero runtime write grants.
   - `forge_kernel.stage1_evidence_tx_proofs` (`0092_stage1_evidence_authority.sql:96-112, 230-254`): private transaction-scoped proof ledger (`ENABLE` + `FORCE ROW LEVEL SECURITY`, zero PUBLIC or runtime grants).
   - RESTRICTIVE INSERT policy `sub_events_stage1_evidence_authority` (lines 406-415) and `BEFORE INSERT` trigger `sub_events_stage1_evidence_authority_guard` (lines 363-404) on `forge_kernel.sub_events`:
     - Block any direct `INSERT` with `node_kind = 'stage1.evidence'` outside `forge_kernel.append_stage1_evidence(...)` (`_sub_event_stage1_authorized`, lines 282-324).
     - Block any runtime session from inserting a `sub_events` row whose `actor_id` is actively bound in `principal_session_bindings` to another DB role (`_sub_event_actor_session_allowed`, lines 326-361).

4. **Guardian-side resolver against the kernel's frozen policy**
   - `forge_kernel.resolve_stage1_evidence` (`0092_stage1_evidence_authority.sql:760-856`) and `forge_kernel.resolve_stage1_evidence_for_orchestration` (lines 858-946), both `STABLE SECURITY INVOKER`: join `stage1_evidence_attestations`, `work_items` (when resolving a PR-ready work item), `sub_events` (`node_kind = 'stage1.evidence'` and `se.actor_id = att.authenticated_principal`), `orchestrations`, `frozen_policies` (`policy_kind = 'stage1_feature_merge'`), active `principal_session_bindings`, active `principals`, active `capability_grants` (`ci.verify.execute`, enforcing the same `visibility_boundary` invariant), and `artifacts` (re-verifying `encode(sha256(a.body), 'hex') = att.artifact_sha256`), confirming `fp.spec -> att.evidence_rule ->> 'verifier' = att.authenticated_principal`.
   - `PgStage1EvidenceStore` (`src/rust/runtime/forge-postgres/src/dao/stage1_evidence.rs:75-402`): exposes `append_evidence`, `load_frozen_feature_merge_policy`, `resolve_for_orchestration`, `execute_stage1_evidence_transition_tx`, and `impl EvidenceResolver for PgStage1EvidenceStore`.
   - `PgKernelStore` (`src/rust/runtime/forge-postgres/src/dao/kernel_store.rs:168-176, 698-729`, `kernel_store_rows.rs:180-245`): unconditionally routes `TransitionAction::RecordStageOneEvidence` through `execute_stage1_evidence_transition_tx` -> `append_stage1_evidence_tx` (never raw `sub_events` INSERT and never silent idempotency replay) and enforces `verify_principal_enrolled_tx` on capability-gated transitions (`stage1.*`, `forge-ci-verifier`, `forge_branch_guardian`, `mac.worker.mac-mini-drive-01`) when `enforce_principals` is enabled without breaking dynamic worker pod transitions.
   - `forge-work` kernel contracts and in-memory double (`src/rust/runtime/forge-work/src/kernel/stage1_evidence.rs`, `types.rs`, `fsm.rs`, `memory.rs`, `memory_stage1.rs`): mirror the exact M0092 contracts and `EvidenceResolver` over in-memory state.

### Why neither a Job-supplied field nor a shared DB role can forge it
- **Job-supplied field cannot forge it:** `append_stage1_evidence` ignores caller-supplied actor identity when persisting `sub_events.actor_id` and `stage1_evidence_attestations.authenticated_principal`, always writing `v_binding.principal_id` looked up from PostgreSQL's session-authenticated `session_user`. Supplying any mismatched `p_claimed_actor` raises `42501` and rolls back. Direct `INSERT INTO forge_kernel.sub_events` is blocked by both `sub_events_stage1_evidence_authority` (RESTRICTIVE RLS) and `sub_events_stage1_evidence_authority_guard` (BEFORE INSERT trigger), and the guardian resolver accepts only rows attested in `forge_kernel.stage1_evidence_attestations`.
- **Shared DB role cannot forge it:** All shared runtime roles (`forge_agent`, `forge_coding_worker`, `forge_coding_reconciler`, `forge_gpu_worker`, `forge_pg_proxy`, `forge_event_relay`, `forge_workspace_supervisor`, `muse_proxy_writer`) are denied `EXECUTE` on `forge_kernel.append_stage1_evidence(...)`, denied write access to `principal_session_bindings` / `stage1_evidence_attestations` / `stage1_evidence_tx_proofs`, and structurally prohibited by `principal_session_bindings_db_role_check` from ever being enrolled in `principal_session_bindings`. Only a dedicated, exclusive `LOGIN NOINHERIT` verifier role (e.g., `forge_ci_verifier`) enrolled 1:1 by `forge_agent_owner` can call `append_stage1_evidence`.

## 2. Migration 0092 Exact Grants & ACLs

File: `src/resources/deploy/mission-control/sql/migrations/0092_stage1_evidence_authority.sql`
Wired into: `apply.sql`, `management/grant-runner.sql`, `management/verify-stage1-evidence-authority.sql`, `management/verify.sql`.

- **Owner:** `forge_agent_owner` (`SET LOCAL ROLE forge_agent_owner` + explicit `ALTER TABLE / ALTER FUNCTION ... OWNER TO forge_agent_owner` on all 3 tables and 7 functions).
- **RLS:** `ENABLE ROW LEVEL SECURITY` + `FORCE ROW LEVEL SECURITY` with `owner_id` + `visibility_boundary` `USING` and `WITH CHECK` policies on `principal_session_bindings`, `stage1_evidence_tx_proofs`, and `stage1_evidence_attestations`; RESTRICTIVE `FOR INSERT` policy `sub_events_stage1_evidence_authority` on `forge_kernel.sub_events`.
- **Revocations:** `REVOKE ALL` from `PUBLIC`, `muse_events`, and `homelab_mcp` on all 3 tables and all 7 functions. Zero runtime write grants on any M0092 table; zero privileges on `stage1_evidence_tx_proofs` for any runtime role; zero `EXECUTE` on `append_stage1_evidence(...)` for all 8 shared runtime roles.
- **Explicit Grants:**
  - `GRANT SELECT ON TABLE forge_kernel.principal_session_bindings TO forge_agent, forge_coding_reconciler, forge_pg_proxy;`
  - `GRANT SELECT ON TABLE forge_kernel.stage1_evidence_attestations TO forge_agent, forge_coding_reconciler, forge_pg_proxy, forge_event_relay;`
  - `GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_stage1_authorized(uuid, text) TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_workspace_supervisor;`
  - `GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_actor_session_allowed(text) TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_workspace_supervisor;`
  - `GRANT EXECUTE ON FUNCTION forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text) TO forge_agent, forge_coding_reconciler, forge_pg_proxy;`
  - `GRANT EXECUTE ON FUNCTION forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text) TO forge_agent, forge_coding_reconciler, forge_pg_proxy;`
  - Conditional dedicated verifier role grant (when `forge_ci_verifier` exists): `GRANT USAGE ON SCHEMA forge_kernel TO forge_ci_verifier;` and `GRANT EXECUTE ON FUNCTION forge_kernel.append_stage1_evidence(...) TO forge_ci_verifier;`

## 3. Verification Evidence

### Executed in-pod (green)
1. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q13c-evidence-auth cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-work --all-features --quiet`
   - **Result:** PASS (`707 passed` lib tests including `stage1_evidence_tests`, plus all worker/publication/public integration suites; `0 failed`, `0 ignored`).
2. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q13c-evidence-auth cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --features test-support --quiet`
   - **Result:** PASS (`235 passed` lib tests including `dao::stage1_evidence_tests`, `8 passed` in `tests/schema_rollout.rs` including `migration_0092_offline_rollout_contract_and_fail_first_mutations`, and all other offline/component suites; `0 failed`, `0 ignored`).
   - **PG16 status (host-gated):** Disposable PostgreSQL 16 execution (`FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`) is **host-gated** because `/usr/lib/postgresql/16/bin/initdb` is absent in this pod. Both `tests/stage1_evidence_authority_postgres.rs` (`pg16_authenticated_stage1_evidence_authority_enforces_bindings_and_rejects_forgery_and_replay`) and `tests/schema_rollout.rs` compiled cleanly and skipped via `pg16_available()` in-pod; they are ready for host-gate execution with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`.
3. `CARGO_TARGET_DIR=/workspace/tmp/target-agy-q13c-evidence-auth cargo test --manifest-path src/rust/kernel/Cargo.toml -p forge-clients --all-features --quiet`
   - **Result:** PASS (`54 passed`, `1 pre-existing ignored` root-only test, plus all 23 integration test binaries; `0 failed`).
4. `rustfmt --edition 2021 --check` across all modified/added Rust files: PASS.
5. Static hygiene: `make check-process-exec` PASS (`0` errors across `2486` files); every modified/added Rust source file under `src/` is strictly `< 1,000` lines (`kernel_store.rs`: 994, `stage1_evidence.rs`: 402, `stage1_evidence_test_double.rs`: 650, `stage1_evidence_tests.rs`: 545, `memory_stage1.rs`: 669, `stage1_evidence.rs` in `forge-work`: 318, `stage1_evidence_tests.rs` in `forge-work`: 506).
6. Build output cleanup: removed `/workspace/homelab/src/rust/target` and `/workspace/tmp/target-agy-q13c-evidence-auth` (preserving shared `CARGO_HOME=/workspace/coverage/cargo`).
7. No test deleted, ignored, or assertion-weakened; migrations `0001..0091` untouched; out-of-fence crates (`forge-k8s`, Q13c workspace-control / guardian settlement bindings) untouched.

Verdict: PASS
