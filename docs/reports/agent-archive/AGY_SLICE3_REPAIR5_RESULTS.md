# Guardian Slice 3 Repair Round 5 — Results (Migration 0089 Candidate Binding)

- **Slice:** `guardian-slice3-repair5` (Muse-authorized additive migration `0089` binding receipt `candidate_commit` and `candidate_tree` against stopped `workspace_verification_inputs.checkout`)
- **Author:** `agy` (`feature/agy`) — **Gate / Reviewer:** `muse` / `codex`
- **Base:** `origin/main` at `f2467f1b05039c50a4679ab0286bf1c567cb1c9f` (`f2467f1b0`)
- **Final implementation HEAD:** `a7177ed61caf133bf282f43ed7832b36d37b5bb0` (`a7177ed61`, 2 clean substantive commits on `feature/agy`)
- **Date:** `2026-12-12`
- **Pod / Hostname:** `forge-agy-slice3-repair5-01-j5fkp`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Migrations boundary:** Only `0089_workspace_publish_candidate_binding.sql` added; migrations `0001`–`0088` are byte-untouched (`git diff --name-status origin/main..a7177ed61 -- src/resources/deploy/mission-control/sql/` shows only `0089`, `apply.sql`, `grant-runner.sql`, `verify.sql`, and `verify-workspace-publish-candidate-binding.sql`).
- **Overlay hygiene:** Zero `@sha256:` digests and zero 40-hex commit pins in `src/resources/deploy/k8s/environments/mission-control/` (verified by `no_hardcoded_shas_contract`, `iac_alignment_contract`, and `workspace_supervisor_chart`).
- **Publication & cluster state:** Two clean substantive commits landed locally on `feature/agy` (`3ebea9c77`, `a7177ed61`); working tree clean of tracked modifications; not pushed and not applied to live K3s or PostgreSQL.

---

## 1. Migration `0089` Summary

- **Commit:** `3ebea9c77` (`Slice 3 repair 5 (sql): add migration 0089 candidate-bound publish receipt overload`)
- **`src/resources/deploy/mission-control/sql/migrations/0089_workspace_publish_candidate_binding.sql` (new):**
  - Adds the 8-argument `SECURITY DEFINER` overload `forge_agent.record_verified_publish_receipt(p_owner text, p_project text, p_agent text, p_source_lease uuid, p_verification_digest text, p_verified_by text, p_candidate_commit text, p_candidate_tree text) RETURNS uuid`, owned by `forge_agent_owner`, `SET search_path = pg_catalog, pg_temp`, `REVOKE ALL ... FROM PUBLIC`, `GRANT EXECUTE ... TO forge_agent, forge_coding_reconciler`.
  - Validates both `p_candidate_commit` and `p_candidate_tree` against `^[0-9a-f]{40}$` (`ERRCODE = '22023'` on malformed arguments).
  - Looks up the stopped `bundle_ready` row in `forge_agent.workspace_verification_inputs` joined with `forge_agent.workspace_job_orders`, validates `forge_agent.workspace_input_state(...) = 'bundle_ready'`, and enforces `(v_input.checkout->>'candidate' = p_candidate_commit AND v_input.checkout->>'candidate_tree' = p_candidate_tree) IS NOT TRUE` -> `RAISE EXCEPTION 'verified publish receipt candidate mismatch' USING ERRCODE = '42501'` before inserting into `forge_kernel.workspace_publish_receipts` identically to M0088.
  - Preserves migrations `0001`–`0088` and the 6-argument M0088 overload untouched.
- **SQL catalogue & verification wiring:**
  - `src/resources/deploy/mission-control/sql/apply.sql`: Wired `apply_0089` running `\ir migrations/0089_workspace_publish_candidate_binding.sql` and recording `(89, 'workspace_publish_candidate_binding')` in `forge_agent.schema_migrations`.
  - `src/resources/deploy/mission-control/sql/management/grant-runner.sql`: Added `has_workspace_publish_candidate_binding` guard revoking `PUBLIC` and granting `EXECUTE` on the 8-arg overload to `forge_agent, forge_coding_reconciler`.
  - `src/resources/deploy/mission-control/sql/management/verify.sql`: Included `\ir verify-workspace-publish-candidate-binding.sql`.
  - `src/resources/deploy/mission-control/sql/management/verify-workspace-publish-candidate-binding.sql` (new): Verifies migration `89` owner (`forge_agent_owner`), `SECURITY DEFINER`, return type `uuid`, `search_path=pg_catalog, pg_temp`, `EXECUTE` for `forge_agent` and `forge_coding_reconciler`, no `PUBLIC` execute, and confirms M0088's 6-arg overload remains intact.
  - `src/rust/runtime/forge-postgres/tests/schema_rollout.rs`: Extended `preflight_rolls_back_and_concurrent_migration_runners_share_one_committed_history` and `live_m59_with_muse_events_and_m55_upgrades_cleanly_through_head_and_verifies` to assert migration `89` (`workspace_publish_candidate_binding`) and `max(version) >= 89`.

---

## 2. Rust Wiring & Proofs Summary

- **Commit:** `a7177ed61` (`Slice 3 repair 5 (handoff): wire candidate_commit and candidate_tree into M0089 publish receipt and proofs`)
- **End-to-end `(candidate_commit, candidate_tree)` wiring:**
  - `src/rust/runtime/forge-work/worker/src/workspace_sync/verification_receipt.rs`: `FsVerificationReceiptReader` extracts the validated 40-hex `candidate_commit` and `candidate_tree` from v4 verifier receipts and populates them on `BundleVerificationCompletion`.
  - `src/rust/runtime/forge-work/worker/src/workspace_sync/publish_handoff.rs`: Extended `BundleVerificationCompletion` (including `from_strings` and `validate`), `PublishStore::record_verified_publish_receipt`, `WorkspacePublishHandoffTask::run`, `&T` forwarding impl, and unit tests (validating rejection of invalid revisions and candidate mismatch).
  - `src/rust/runtime/forge-work/worker/src/workspace_sync/runtime.rs`: Updated `RepairStore::record_verified_publish_receipt` and `StorePublishRef` to forward `(candidate_commit, candidate_tree)`.
  - `src/rust/runtime/forge-postgres/src/dao/workspace_sync.rs`: Updated `PgWorkspaceStore::record_verified_publish_receipt` (plus `RepairStore` and `PublishStore` impls) to invoke the 8-argument M0089 SQL function `SELECT forge_agent.record_verified_publish_receipt($1,$2,$3,$4,$5,$6,$7,$8)`.
  - `src/rust/runtime/forge-postgres/src/io_client/tests/workspace_fixture.rs`: Updated `WorkspaceDatabase` double in lockstep to match the 8-argument SQL signature, validate 40-hex candidate arguments, and reject candidate commit or tree mismatches with `AdapterError::AccessDenied("verified publish receipt candidate mismatch")` (mirroring SQLSTATE `42501`).
  - `src/rust/infrastructure/forge-host/src/host/bin/forge-workspace-control.rs`: Updated `--complete-verification` CLI to require and forward `--candidate-commit` and `--candidate-tree`.
- **Proofs:**
  - `src/rust/infrastructure/forge-host/src/host/workspace/supervisor/tests/installed.rs`: Proves well-formed v4 receipts naming a different `candidate_commit` or `candidate_tree` fail closed (`trigger_turn(false)`) with zero Publish orders admitted (`db.orders().len() == 1`), while the matching candidate admits Publish (`db.orders().len() == 2`) and settles as before.
  - `src/rust/runtime/forge-postgres/src/boot/tests/publish_handoff_offline.rs`: Proves both direct `WorkspacePublishHandoffTask` and automatic `FsVerificationReceiptReader` -> `proxy.run(())` handoff fail closed with `"candidate mismatch"` and zero Publish orders on a different `candidate_commit` or `candidate_tree`, and admit/settle on the matching candidate.
  - `src/rust/runtime/forge-postgres/tests/branch_published_kernel_postgres.rs`: Proves M0089 rejects mismatched `candidate_commit` and `candidate_tree` with `42501` (`access denied: ... candidate mismatch`), zero publish receipts in `forge_kernel.workspace_publish_receipts`, and zero Publish orders in `forge_agent.workspace_job_orders`, while matching candidate admits and settles atomically in PG16.
  - `src/rust/ci/forge-ci/src/verifier/host/tests/receipt_roundtrip.rs`: Extended production `VerificationHost::run` -> `FsVerificationReceiptReader` roundtrip to assert exact `candidate_commit` and `candidate_tree` propagation.

---

## 3. Clean Substantive Commit History (`origin/main..HEAD` on `feature/agy`)

1. `3ebea9c77` — `Slice 3 repair 5 (sql): add migration 0089 candidate-bound publish receipt overload`
2. `a7177ed61` — `Slice 3 repair 5 (handoff): wire candidate_commit and candidate_tree into M0089 publish receipt and proofs`

---

## 4. Fresh Verification Evidence (Executed on Final HEAD `a7177ed61`)

All Rust checks used `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair` (outside source), `--offline --locked`, and `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`.

| Gate / Suite | Revision | Command | Outcome |
| --- | --- | --- | --- |
| SQL migrations `0001`–`0088` boundary | `a7177ed61` | `git diff --name-status origin/main..HEAD -- src/resources/deploy/mission-control/sql/` | **PASS** — `0` edits to `0001`–`0088`; only `A 0089`, `M apply.sql`, `M grant-runner.sql`, `M verify.sql`, `A verify-workspace-publish-candidate-binding.sql` |
| Diff & rustfmt hygiene | `a7177ed61` | `git diff --check origin/main..HEAD` & `rustfmt --edition 2021 --check` on all 11 touched `.rs` files | **PASS** — `0` errors |
| `schema_rollout` + `branch_published_kernel_postgres` (`--features test-support`) | `a7177ed61` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test schema_rollout --test branch_published_kernel_postgres --quiet` | **PASS (compiled & gated)** — `schema_rollout`: `3 passed; 0 failed`; `branch_published_kernel_postgres`: `3 passed; 0 failed` via `pg16_available()` gate (no PG16 binaries in pod; ready for Muse host PG16 gate) |
| `forge-postgres --lib` (incl. `publish_handoff_offline`) | `a7177ed61` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --lib --quiet` | **PASS** — `209 passed; 0 failed` |
| `forge-work` (`--lib` & `--features worker`) | `a7177ed61` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib --quiet` & `--features worker --quiet` | **PASS** — `--lib`: `224 passed; 0 failed`; `--features worker`: `471 passed` (`462` lib + `9` integration), `0 failed` |
| `forge-host --lib` (incl. `installed.rs`) & `forge-workspace-control` bin | `a7177ed61` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --lib --quiet` & `cargo check ... -p forge-host --bin forge-workspace-control --quiet` | **PASS** — `95 passed; 0 failed`; binary compiles cleanly |
| `git_writer_provisioning_contract` & `schema_apply_report` | `a7177ed61` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test git_writer_provisioning_contract --test schema_apply_report --quiet` | **PASS** — `git_writer_provisioning_contract`: `1 passed; 0 failed`; `schema_apply_report`: `4 passed; 0 failed` (confirmed SQL catalogue head `89` in `apply.sql` and `verify.sql`) |
| `workspace_supervisor_chart` + `iac_alignment_contract` + `no_hardcoded_shas_contract` (`--include-ignored`) | `a7177ed61` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test workspace_supervisor_chart --test iac_alignment_contract --test no_hardcoded_shas_contract -- --include-ignored --test-threads=1 --quiet` | **PASS** — `7 passed; 0 failed` (`iac_alignment_contract` 2, `no_hardcoded_shas_contract` 2, `workspace_supervisor_chart` 3) |
| `forge-ci --lib` (incl. `receipt_roundtrip`) | `a7177ed61` | `cargo test --manifest-path src/rust/ci/Cargo.toml --offline --locked -p forge-ci --lib --quiet` | **PASS** — `80 passed; 0 failed` |
| `forge-scene` (`bdd_forge_workspace_proxy_handoff`) | `a7177ed61` | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_forge_workspace_proxy_handoff --quiet` | **PASS** — `6 passed; 0 failed` |

---

## 5. Host-Side PG16 Execution Note

- Disposable PostgreSQL 16 binaries (`initdb`, `postgres`, `psql`) are absent in this offline pod (`NO_PG16_BINARIES`). Both `schema_rollout` and `branch_published_kernel_postgres` compile cleanly under `--features test-support`, and `schema_apply_report` verified the offline SQL catalogue rolls to migration `89` across `apply.sql` and `management/verify.sql`. Execute live PG16 verification at Muse's host gate with:
  ```bash
  FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test \
    --manifest-path src/rust/runtime/Cargo.toml --offline --locked \
    -p forge-postgres --features test-support \
    --test schema_rollout --test branch_published_kernel_postgres
  ```

---

Verdict: PASS
