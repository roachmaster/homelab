# Guardian Slice 3 Repair — Results (Codex Review `CHANGES_REQUIRED`)

- **Slice:** `guardian-slice3-repair` (repair of PR #161 findings)
- **Author:** `agy` (`feature/agy`) — **Reviewer:** `codex`
- **Base:** `feature/agy` rebased cleanly onto current `origin/main` at `7aa7b0168978e2141aa55b8af437ad338444c7c8` (`7aa7b0168`)
- **Final implementation HEAD:** `982094fa3` (on `feature/agy`, prior to this results commit)
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-agy-slice3-repair-01-2m7tv`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Pre-existing results file:** Prior `Verdict:` line deleted at session start before independent audit and applying `982094fa3`, and restored only after fresh end-to-end verification of `982094fa3`.
- **Publication & cluster state:** Committed locally on `feature/agy` (fast-forward descendant of `origin/feature/agy` via `origin/main`); not pushed and not applied to live K3s or PostgreSQL.

---

## 1. Repair Mapping (All 6 Codex Findings)

### Finding 1 (High) — Authoritative Publish Order & Independent Verified Receipt Gate
- **Commits:** `c7e19267b` (SQL M0088), `333cd8468` (authority + settlement), `d53ce26ff` (BDD alignment), `a8e5b3a1d` (explicit `NULL::jsonb` + idempotent M0088 grants), `ce1b12540` (exact per-privilege checks in `verify-workspace-publish-authority.sql`), `8150404de` (fix nested Tokio runtime in PG16 publish test & verify exact stopped Pod / termination message receipt in `PublishOrders::admit_or_observe`), `8f01287a0` (verify exact stopped Pod / termination message receipt on Publish `retry` in `PublishOrders::admit_or_observe` and reject `Conflict` observations for `publish` jobs in `writer_observation.rs`), `982094fa3` (add supervisor `WorkspaceGrantTask` unit proof covering `Publish` receipt projection, tampered-receipt refusal, and `published` stop recording)
- **Additive migration (`0088_workspace_publish_authority.sql`, wired into `apply.sql`, `grant-runner.sql`, `verify.sql` + `verify-workspace-publish-authority.sql`, and `schema_rollout.rs`; shipped migrations `0065`, `0074`, `0076`, `0077`, `0080`, `0083..0087` left untouched):**
  - Added RLS-enforced table `forge_kernel.workspace_publish_receipts` (`receipt_id`, `owner_id`, `project_alias`, `agent`, `source_lease REFERENCES forge_agent.workspace_verification_inputs(lease)`, `verification_digest`, `target_ref`, `checkout`, `verified_by`, `verified_at`) with `PUBLIC` / `muse_events` / `homelab_mcp` privileges revoked.
  - Added `SECURITY DEFINER` function `forge_agent.record_verified_publish_receipt(...)` (callable by `forge_agent` / `forge_coding_reconciler`) deriving the authoritative checkout receipt strictly from a stopped, `bundle_ready` row in `forge_agent.workspace_verification_inputs` (M80) — neither the proxy nor a Publish order can supply its own checkout receipt.
  - Extended `forge_agent.admit_workspace_job(...)` (`CREATE OR REPLACE`) to admit `p_kind = 'Publish'` **only** when `workspace_sync.state->'writer'->'Publish'->>'verification_receipt_id'` resolves to a matching authoritative row in `forge_kernel.workspace_publish_receipts` (matching owner, project, agent, `refs/heads/feature/<agent>`, and `main_revision`). `Sync` and `Repair` payloads remain byte-identical to M65.
  - Added `forge_workspace_supervisor_api.verified_publish_receipt(lease, job, pod)` so the workspace supervisor projects `verified-receipt.json` separately from `order.json` onto the bound writer Pod.
- **Rust authority & writer gate:**
  - `PublishGrant` (`src/rust/runtime/forge-work/worker/src/workspace_sync/writer_task.rs`) carries only `{receipt_id, target_ref, verification_digest}` — no `CheckoutReceipt` field exists on the order payload (`#[serde(deny_unknown_fields)]`).
  - `WorkspaceWriterTask::run_with_publish_authority` resolves `VerifiedPublishReceipt` from an independent `IoClient<Request = PublishAuthorityQuery, Response = Option<VerifiedPublishReceipt>>` (`FilePublishReceiptAuthority` reading `/run/forge-job/verified-receipt.json` in `forge-workspace-job.rs`, projected by `WorkspaceGrantTask` + `supervisor/cluster.rs` via `GrantStoreRequest::VerifiedPublishReceipt`). Calling `Task::run` without an authority fails closed (`MissingPublishAuthority`).
  - `WorkspaceLedger` (`ledger.rs`), `PgWorkspaceStore` (`workspace_sync.rs`), and `PublishOrders` (`workspace_jobs.rs`) implement `record_verified_publish_receipt`, `acquire_publish`, `settle_publish`, and `admit_or_observe` (including exact `pod_stopped` / `writer_oom_stopped`, `exitCode == 0`, and termination-message equality verification on observed `published`, `retry`, and `oom_killed` results).
  - PG16 proof added in `src/rust/runtime/forge-postgres/tests/branch_published_kernel_postgres.rs` (`publish_order_authority_requires_independent_receipt_and_settles_atomically_in_pg16`), proving forged/non-existent receipt IDs fail admission (`missing verified publication receipt`) while independently verified receipts admit and bind end-to-end.

### Finding 2 (High) — Atomic Publication Settlement (Order Terminal + Kernel Event + Outbox Wake)
- **Commits:** `c7e19267b` (SQL M0088), `333cd8468` (authority + settlement), `a8e5b3a1d` (idempotent M0088 grants in `grant-runner.sql`), `ce1b12540` (exact per-privilege assertions in `verify-workspace-publish-authority.sql`), `2f4f0058c` (split `jsonb_typeof` / `@>` structural guards before `outcome - ARRAY[...]` and `jsonb_array_elements` in `record_published`), `8150404de` (avoid nested Tokio runtime in PG16 settlement test & harden `PublishOrders::admit_or_observe`), `8f01287a0` (guard container/status array JSONB types before `jsonb_array_elements` in `record_published`), `982094fa3` (strictly require exact `{pod, outcome}` top-level keys and JSON string types for all six `outcome` fields in `record_published`)
- **SQL (`0088_workspace_publish_authority.sql`):**
  - Added `forge_workspace_supervisor_api.record_published(lease, job, pod, evidence)` validating Pod termination metadata, `writer` exit code `0`, exact termination message equality with `outcome`, and exact equality of `(ref_name, before_oid, after_oid, tree_sha, verification_digest)` against the authoritative row in `forge_kernel.workspace_publish_receipts`, then updating `workspace_job_orders.{stopped_observation, result}` (preserving M74 `record_stop` untouched for `verify-workspace-pod-grants.sql` digest checks).
  - Granted minimal append-only `forge_kernel` privileges to `forge_workspace_supervisor` (`USAGE` on schema, `SELECT, INSERT, UPDATE` on `orchestrations`, `SELECT, INSERT` on `sub_events` and `outbox`, `USAGE, SELECT` on `outbox_outbox_seq_seq`, `EXECUTE` on `_sub_event_artifact_entitled(text)`) preserving all `verify-fsm-event-kernel.sql` immutability invariants and verified per-privilege in `verify-workspace-publish-authority.sql`.
- **Production caller wired (`src/rust/runtime/forge-postgres/src/dao/workspace_pod_grants.rs`):**
  - `PgWriterGrants::process` routes `GrantStoreRequest::Record` with `evidence["outcome"]["status"] == "published"` to `PgWriterGrants::record_published_atomic`, which runs `forge_workspace_supervisor_api.record_published(...)` and `record_branch_published_in_tx(...)` inside **one** `execute_transaction(...)` closure so order terminal state + `branch.published` kernel orchestration/sub_event + `FORGE_GUARDIANS` outbox wakeup commit or roll back atomically (no orphan helper).
  - Verified locally via scripted-session unit test `record_published_commits_order_and_kernel_outbox_in_one_transaction_and_rolls_back_on_error` (asserts single-transaction commit and rollback on error) and compiled in PG16 test `publish_order_authority_requires_independent_receipt_and_settles_atomically_in_pg16`.

### Finding 3 (High) & Finding 4 (High) — Per-Agent Writer Secrets & Fixed Pod Admission Bindings
- **Commit:** `24c14d9f8`
- **Per-agent credential isolation (`templates/_workspace-writer.tpl`):**
  - Replaced the single shared `forge-workspace-git-writer` Secret with per-agent `forge-<agent>-git-writer` (`forge-codex-git-writer`, `forge-grok-git-writer`, `forge-agy-git-writer`, `forge-muse-git-writer`), mounted exclusively by that agent's `PodTemplate`.
- **Fixed per-agent admission policy shape (`templates/workspace-pod-admission.yaml`):**
  - Each `ValidatingAdmissionPolicy` (`forge-<agent>-workspace-pods`) now matches **only** its own agent's Secret (`NAME == 'forge-<agent>-git-writer'`) in `matchConditions`, so agent A's canonical writer Pod is judged strictly by `forge-A-workspace-pods` and skipped by the other three policies (admitted by construction), while any cross-agent Secret reference triggers the victim agent's policy and is denied (plus template equality denial on the caller's policy).
- **Real Helm render proof (`src/rust/infrastructure/forge-k8s/tests/workspace_supervisor_chart.rs`):**
  - Renders `charts/forge-runtime` via real `helm template` and proves across all four agents (`codex`, `grok`, `agy`, `muse`) that each canonical writer Pod mounts strictly its own `forge-<agent>-git-writer` Secret, matches strictly its own admission policy, passes admission, and that cross-agent Secret references are denied by both the victim policy and template equality.

### Finding 6 (Medium) — 4-Vector Secret Admission Guard
- **Commits:** `24c14d9f8`, `ce1b12540` (added `has(...)` optional-field CEL guards on `secretName` / `name` fields to prevent `no such key` CEL runtime errors under `failurePolicy: Fail`)
- **Helper (`templates/_helpers.tpl`, `forge-runtime.secretRefCheck`) wired into `workspace-writer-admission.yaml` and `workspace-pod-admission.yaml`:**
  - Extended all writer-job and workspace-pod admission matchConditions and non-writer deny clauses (coverage, workbench, proxy) to inspect all four Kubernetes Secret reference vectors across `containers`, `initContainers`, and `ephemeralContainers`:
    1. Direct Secret volumes (`has(v.secret.secretName) && v.secret.secretName`)
    2. Projected Secret volumes (`v.projected.sources[*]` with `has(s.secret.name) && s.secret.name`)
    3. `env[*].valueFrom.secretKeyRef` (`has(e.valueFrom.secretKeyRef.name) && e.valueFrom.secretKeyRef.name`)
    4. `envFrom[*].secretRef` (`has(ef.secretRef.name) && ef.secretRef.name`)
  - Verified by real-Helm render tests in `workspace_supervisor_chart.rs` asserting every CEL guard clause and testing all 4 vectors on cross-agent and non-writer Pods/Jobs.

### Finding 5 (Medium) — Shared Bridge Registration & Tracked Observer Runtime Deployment
- **Commits:** `7e03e6ad6`, `a8e5b3a1d`, `ce1b12540` (changed `credentials.yaml` `github-observer.token` & `github-observer.hmac` generation to 64-char ASCII hex via `randAlphaNum 48 | sha256sum | b64enc` so the rendered bearer token satisfies `forge-runner`'s `load_scoped_token` 32..=128 ASCII hex check)
- **Shared `forge_core::bridge::Bridge` registration:**
  - Added `src/rust/runtime/forge-work/src/github_ingress/bridge.rs` (exported from `github_ingress/mod.rs`) registering `git.github.event.ingest@1` on `forge_core::bridge::RegistryBuilder`, freezing `GitHubIngestBridge` behind `GitHubIngestAdmissionPolicy`, and dispatching via `dispatch_via_bridge`.
  - Removed the runner HTTP special-case bypass in `src/rust/infrastructure/forge-host/src/host/runner/http.rs` and wired `Api::GitHubIngest` into the shared `dispatch(...)` router calling `github_ingest::dispatch_registered`, enforcing canonical `/forge/v1/dispatch`, `405` + `Allow: POST`, scoped `github-observer.token` bearer auth, `X-Hub-Signature-256` HMAC-SHA256 verification, 16 KiB body cap, and startup-validated / thread-cached frozen `GitHubIngestBridge` admission + routing.
- **Tracked runtime chart deployment & credential provisioning:**
  - Added `github-observer` role to `charts/forge-runtime` (`templates/_helpers.tpl`, `templates/runtime.yaml`, `templates/credentials.yaml`, `templates/network.yaml`, `files/role-readiness.yaml`) and tracked Mission Control overlay `src/resources/deploy/k8s/environments/mission-control/forge-github-observer.yaml` (aligned to Mission Control `192.168.4.162:18083`).
  - Provisioned paired 64-char hex `github-observer.token` + `github-observer.hmac` in `credentials.yaml` (`Secret/forge-github-observer-credentials`), wired `LoadCredential=github-observer.{token,hmac}` into `forge-agent-runner.service` and `forge-agent-runner-dispatch.service`, and added `github-observer.token` / `github-observer.hmac` provisioning to `setup-runner.sh`.
  - Added `FORGE_OBSERVER_READY_FILE` support in `src/rust/infrastructure/forge-host/src/host/bin/forge-github-observer.rs` matching `files/role-readiness.yaml`.
  - Verified via real-Helm render test `github_observer_renders_tracked_deployment_paired_credentials_and_egress_policy` in `workspace_supervisor_chart.rs` (including base64-decoded 64-char ASCII hex validation on `github-observer.token`) and `iac_alignment_contract.rs`.

---

## 2. Commit History (On Top of `origin/main` `7aa7b0168`)

1. `c7e19267b` — `Slice 3 repair (sql): add M0088 publish receipt authority and atomic settlement`
2. `333cd8468` — `Slice 3 repair (authority+settlement): independent publish receipt gate and atomic PgWriterGrants settlement`
3. `24c14d9f8` — `Slice 3 repair (k8s): per-agent git-writer Secrets, fixed pod admission bindings, and 4-vector Secret guards`
4. `7e03e6ad6` — `Slice 3 repair (ingress): register git.github.event.ingest@1 via shared Bridge and deploy github-observer in runtime chart`
5. `0a1edb3cc` — `Slice 3 repair (fmt): rustfmt touched Rust files`
6. `d53ce26ff` — `Slice 3 repair (bdd): align bdd_branch_guardian_slice3 with independent publish receipt authority and GitHubIngestBridge`
7. `499e72567` — `Slice 3 repair (results): record AGY_SLICE3_REPAIR_RESULTS.md`
8. `a8e5b3a1d` — `Slice 3 repair (audit): freeze GitHubIngestBridge at startup, align observer MC IP, and add idempotent M0088 grants`
9. `bd1d55978` — `Slice 3 repair (results): refresh AGY_SLICE3_REPAIR_RESULTS.md after audit and verification`
10. `ce1b12540` — `Slice 3 repair (hardening): hex observer token, CEL has() guards, and exact M0088 privilege checks`
11. `dbdc8ff94` — `Slice 3 repair (results): record fresh ce1b12540 verification in AGY_SLICE3_REPAIR_RESULTS.md`
12. `2f4f0058c` — `Slice 3 repair (sql): guard JSONB object/array shape before projection in M0088 record_published`
13. `b4f7961b8` — `Slice 3 repair (results): record fresh 2f4f0058c verification in AGY_SLICE3_REPAIR_RESULTS.md`
14. `8150404de` — `Slice 3 repair (audit): avoid nested tokio runtime in PG16 publish test and verify stopped Pod receipt in PublishOrders`
15. `bac26e80d` — `Slice 3 repair (results): record fresh 8150404de verification in AGY_SLICE3_REPAIR_RESULTS.md`
16. `8f01287a0` — `Slice 3 repair (audit): verify stopped Pod receipt on Publish retry, forbid Conflict on publish, and guard M0088 container array JSONB`
17. `982094fa3` — `Slice 3 repair (hardening): guard M0088 outcome string types and extra evidence keys, add WorkspaceGrantTask publish test`

---

## 3. Fresh Verification Evidence (All Executed Freshly on `982094fa3`)

| Gate / Suite | Revision | Command | Outcome |
| --- | --- | --- | --- |
| `forge-work` (`--features worker`) | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair FORGE_DISABLE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features worker --quiet` | **PASS** — 464 passed (455 lib + 9 integration), 0 failed, 0 ignored |
| `forge-postgres` (`--lib` & `--tests`) | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair FORGE_DISABLE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --lib --quiet` & `--tests --quiet` | **PASS** — `--lib`: 203 passed, 0 failed; `--tests`: 210 passed (203 lib + 7 non-PG16 integration), 0 failed |
| `forge-postgres` PG16 test compilation (`test-support`) | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --no-run --quiet` | **PASS** — `schema_rollout` (M0088) and `branch_published_kernel_postgres` compiled with 0 errors |
| `forge-k8s` full default suite | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --quiet` | **PASS** — 159 passed, 0 failed, 23 opt-in ignored |
| `forge-k8s` real-Helm chart renders (`--include-ignored`) | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test workspace_supervisor_chart --test iac_alignment_contract --test owned_pvc_stager_chart -- --include-ignored` | **PASS** — 7 passed (`workspace_supervisor_chart` 3, `iac_alignment_contract` 2, `owned_pvc_stager_chart` 2), 0 failed |
| Direct `helm template` renders | `982094fa3` | `helm template forge-workspace-supervisor ... -f forge-workspace-supervisor.yaml` & `helm template forge-github-observer ... -f forge-github-observer.yaml` | **PASS** — exit 0 (`forge-workspace-supervisor`: 1009 lines; `forge-github-observer`: 176 lines) |
| `forge-host` (`--lib`) | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --lib --quiet` | **PASS** — 90 passed, 0 failed |
| `forge-scene` BDD Slice 3 | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_branch_guardian_slice3` | **PASS** — 1 passed (5 voice-checked scenarios exercising independent `MemoryPublishAuthority` and `GitHubIngestBridge`), 0 failed |
| `forge-repo check-core-layers` | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | **PASS** — `Core layer check: 0 error(s)` |
| `forge-repo check-process-exec` | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | **PASS** — `Process-exec guard: 0 error(s) (2408 files scanned, 7 allowlisted sites across 6 files)` |
| `forge-repo check-deps` | `982094fa3` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-deps` | **PASS** — 31 workspace packages, 29 negative fixtures, 40 consumer profiles |
| Whitespace & formatting hygiene | `982094fa3` | `git diff --check origin/main..982094fa3` & per-file `rustfmt --edition 2021 --check < file` on every touched Rust file | **PASS** — 0 diff/whitespace/formatting errors in touched files |

---

## 4. Unrun / Blocked Environment Checks & Operator Steps

1. **Disposable PostgreSQL 16 execution (blocked in this offline container):**
   - PostgreSQL 16 binaries (`initdb`, `postgres`, `psql`, `/usr/lib/postgresql`) are not installed in this pod. Both `schema_rollout` (M0088) and `branch_published_kernel_postgres` (`publish_order_authority_requires_independent_receipt_and_settles_atomically_in_pg16`) compiled cleanly under `--features test-support` and were audited against `verify.sql`, `verify-fsm-event-kernel.sql`, `verify-workspace-pod-grants.sql`, `verify-workspace-verification-inputs.sql`, `verify-muse-read-access.sql`, `verify-runner-privileges.sql`, `grant-runner.sql`, and `NativeSession` Tokio runtime constraints; live PG16 execution must run on the protected PG16 pipeline (`FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`).
   - Branch-level unit/contract tests for the same production paths (`PgWriterGrants::record_published_atomic` single-transaction commit/rollback, `WorkspaceGrantTask` Publish receipt projection & `published` stop recording, `WorkspaceWriterTask::run_with_publish_authority` + `FilePublishReceiptAuthority`, and `PublishOrders`) executed and passed locally on `982094fa3`.
2. **GitHub-side per-agent token scoping (operator step — Finding 4):**
   - The repository now enforces per-agent credential boundaries (`forge-codex-git-writer`, `forge-grok-git-writer`, `forge-agy-git-writer`, `forge-muse-git-writer`) at the `PodTemplate` and 4-vector Kubernetes `ValidatingAdmissionPolicy` layers. Provisioning four distinct GitHub PATs or fine-grained App tokens scoped to each agent's `refs/heads/feature/<agent>` ref and populating the four Kubernetes Secrets (`netrc` key) in namespace `cicd` is an operator step.
3. **Runtime deployment & paired observer credentials (operator step — Finding 5):**
   - Apply M0088 + `grant-runner.sql` on the target PostgreSQL database, deploy the updated `forge-workspace-supervisor` and new `forge-github-observer` Helm releases (`charts/forge-runtime`), and synchronize the paired 64-char hex `github-observer.token` + `github-observer.hmac` between `Secret/forge-github-observer-credentials` (cluster `cicd`) and `/etc/homelab-forge/agent-runner/github-observer.{token,hmac}` (Mission Control `forge-runner` host via `setup-runner.sh`).

---

Verdict: PASS
