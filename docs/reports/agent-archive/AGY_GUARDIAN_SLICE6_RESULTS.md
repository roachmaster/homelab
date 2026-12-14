# Guardian Slice 6 — Defect DLQ Ratchet + Retirement Results

- **Slice:** `slice-6-defect-dlq-agent-ratchet` (Defect DLQ routes `defect.dlq.{claim,settle}`, agent `FORGE_DEFECTS` consumer, Main guardian `QuarantinePrecheck`, and retirement of host `forge-publication-worker` poll loop + legacy Jenkins observer modules)
- **Author:** `agy` (`feature/agy`) — **Reviewer:** `grok`
- **Base:** `origin/main` at `8a923fdb8976a69446f3283c2f3150a0368c39ae` (`8a923fdb8`)
- **Final implementation HEAD:** `be9e74440c4826246dda566c20bef4cc27956811` (`be9e74440`, 4 clean substantive commits on `feature/agy`; `96 files changed, 5622 insertions(+), 5581 deletions(-)`)
- **Date:** `2026-12-12`
- **Pod / Hostname:** `forge-agy-q4-slice6-01-7vqpl`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`
- **Migrations boundary:** `src/resources/deploy/mission-control/sql/` has zero modifications (`git diff --name-only origin/main -- src/resources/deploy/mission-control/sql/` is empty). Migrations `0001`–`0089` are byte-untouched; the existing `0087_branch_guardian_and_defects.sql` ledger (`forge_kernel.branch_defects`) plus `0083`/`0084` (`orchestrations`, `sub_events`, `outbox`) satisfied all Slice 6 requirements with zero new schema needed.
- **No shell scripts / raw process exec:** Zero shell scripts added; zero `Command::new` / `std::process` calls introduced in Slice 6 deliverables.
- **Publication & cluster state:** Four clean substantive commits landed locally on `feature/agy`; working tree clean of tracked modifications; not pushed and not deployed to live K3s or PostgreSQL.

---

## 1. Substantive Commits on `feature/agy`

1. **`bc6dc2935eb49d3d30b1186e3996d21879b5241e`** — `Guardian Slice 6 (dlq+precheck): add defect.dlq routes, agent consumer, and Main QuarantinePrecheck`
   - Added `forge_work::branch_guardian::dlq` (`mod.rs`, `codec.rs`, `consumer.rs`, `memory.rs`):
     - Frozen shared bridge `dlq_bridge()` registering `defect.dlq.claim@1` and `defect.dlq.settle@1` under `DlqAdmission` (authorized principal: `forge_coding_worker`), with strict payload/route validation and pure `compute_settle_transition()` state machine shared between `MemoryDlqStore` and `PgDefectDlqStore`.
     - `DefectConsumer`: subscribes to `forge.defects.{main,rc}.<agent>` and `forge.defects.{main,rc}.unclaimed`, dispatches `defect.dlq.claim` / `defect.dlq.settle` exclusively through `dlq_bridge()`, rejects foreign-agent private subjects before store access, and converts claimed defects into `DefectRepairTask` scoped to `refs/heads/feature/<assigned_agent>`.
     - `MemoryDlqStore`: in-memory `DlqStorePort` (`IoClient`) enforcing migration `0087` lease expiry, `no_progress_streak`, `unclaimed_pool` escalation, and peer-branch `open_defect_for_branch` matching.
   - Enabled `QuarantinePrecheck` in the single shared `BranchGuardian` FSM (`src/rust/runtime/forge-work/src/branch_guardian.rs`):
     - When `BranchGuardianConfig::Main` receives `Turn.open_defect` with `required_order.rank() > default_order.rank()` (`RcExternalBrowserE2e` > `MainEmbeddedE2e`), admission runs read-only `GitRequest::InspectRef` (with echo suppression) and executes Order-3 `Verify` against `feature/<agent>` before touching `refs/heads/main`.
     - On `PrecheckSettled(Pass)` proceeds to `FetchAndStage` -> Order-2 `Verifying` -> `Promoted` (carrying `open_defect` in `StoreRequest::Settle` for atomic defect resolution).
     - On `PrecheckSettled(Fail)` returns `Decision::Quarantined` without staging/mutating `refs/heads/main`, increments `repair_attempts` (or transitions to `unclaimed_pool` when `next_attempts >= max_attempts`), and re-emits `FORGE_DEFECTS` (`forge.defects.rc.<agent|unclaimed>`).
   - Extended `forge_clients::jetstream::PullClient` allowlist to accept `GUARDIAN_STREAM` (`FORGE_GUARDIANS`) and `DEFECT_STREAM` (`FORGE_DEFECTS`).
   - Added unit/component tests in `forge_work::branch_guardian::tests` covering precheck fail, spent-budget escalation, precheck pass -> promote, `dlq_bridge` admission/payload/version guards, and `DefectConsumer` lifecycle.

2. **`e3f9bf1b32ca3efaf3cd902eec4b46fac0e488b2`** — `Guardian Slice 6 (postgres+host): wire PgDefectDlqStore and defect.dlq.* front-door dispatch`
   - Added `forge_postgres::PgDefectDlqStore` (`src/rust/runtime/forge-postgres/src/dao/defect_dlq.rs`, scripted unit tests in `defect_dlq_tests.rs`, PG16 integration suite in `tests/defect_dlq_postgres.rs`):
     - Implements `DlqStorePort` (`IoClient`) over migration `0087`'s `forge_kernel.branch_defects` under transaction-local internal RLS (`forge.kernel_owner`, `forge.kernel_boundary = 'internal'`).
     - `defect.dlq.claim`: `FOR UPDATE SKIP LOCKED` selecting `open` (author/assigned), `unclaimed_pool`, or expired `claimed` leases with deterministic priority ordering.
     - `defect.dlq.settle`: validates active lease token + expiry + agent ownership, applies `compute_settle_transition`, updates `branch_defects`, appends an immutable `forge_kernel.sub_events` record (`node_kind = 'defect_dlq'`) on the defect's `guardian_turn_id`, and atomically inserts `forge_kernel.outbox` rows on `FORGE_DEFECTS` when re-emitted or escalated to `unclaimed_pool`.
     - Exposes `open_elevated_defect`, `record_precheck_failure`, and `resolve_defect` for Main-guardian `QuarantinePrecheck` integration.
   - Wired `DefectDlqIngress` into `forge-host` (`src/rust/infrastructure/forge-host/src/host/runner/http/defect_dlq.rs`, `credentials.rs`, `http.rs`, `forge-runner.rs`, loopback integration test in `http/tests/defect_dlq.rs`):
     - Scoped `coding-worker.token` bearer credential (collision-checked against all reserved runner tokens), enforcing `/forge/v1/dispatch` `POST` and forwarding directly through frozen `dlq_bridge()` with zero runner-side ledger logic.

3. **`16bd39aefcdb55ae4d1acd75a7331d8152a0bb4a`** — `Guardian Slice 6 (retire): remove forge-publication-worker poll loop and Jenkins observer modules`
   - Retired the host `forge-publication-worker` binary (`src/rust/infrastructure/forge-host/src/host/bin/forge-publication-worker.rs`), `Cargo.toml` `[[bin]]` entry, `DaemonKind::PublicationWorker` / `PUBLICATION_WORKER_BINDING` / `PublicationWorkerHost` / `assemble_publication_worker`, `PublicationWorker::run_forever` / `run_until_idle` / `wait_stop` poll loop, and `forge-postgres::boot::publication_composition` worker/observer builders (retaining standalone `external_delivery_worker` over `forge-ci-service`).
   - Removed `forge-work::publication`'s legacy Jenkins observer modules (`jenkins_observer.rs`, `jenkins_observer_test.rs`, `jenkins_lifecycle/{mod,producer_history,tests}.rs`, `native_jenkins/lifecycle_tests.rs`, `ForgeJenkinsPort`, and `OBSERVER_EXEC_BINDING` / `ObserverExecFactory` registrations). Replaced remaining transport references in `trusted_delivery`, `post_merge_provider`, `forge-ci`, and `forge-scene` tests with `forge-ci-service` (`CiVerifierPort` / `CiServiceClient`).
   - Verified no codebase path treats manual workbench pushes or Muse's operator bundle harvest as an automated system publication path.

4. **`be9e74440c4826246dda566c20bef4cc27956811`** — `Guardian Slice 6 (bdd): add branch_guardian_slice6 feature and scenario bindings`
   - Added `src/rust/authoring/forge-scene/features/branch_guardian_slice6.feature` (voice-checked) and `src/rust/authoring/forge-scene/tests/bdd_branch_guardian_slice6.rs` covering 4 end-to-end scenarios:
     1. Induced Order-3 `rc` defect auto-claimed on `feature/<agent>`, blocking `main` in `QuarantinePrecheck` without staging until Order-3 passes, then promoting cleanly `main -> rc -> release` with defect resolution and `forge.releases.ready`.
     2. Spent repair budget escalation to `unclaimed_pool` with `forge.defects.rc.unclaimed` wakeup and peer takeover onto `refs/heads/feature/grok` (`verifying_high_order`).
     3. Expired defect lease rejection (`LeaseExpired`) and fresh reclaim with a new `lease_token`.
     4. Front-door `dlq_bridge()` admission denial for non-worker principals and payload-mismatch rejection with zero store mutations.

---

## 2. Gate Verification Matrix

All checks ran offline and locked (`--offline --locked`) against `CARGO_TARGET_DIR=/workspace/tmp/target-guardian-slice6` with `TMPDIR=/var/tmp` where provider state-root walk requires sticky `1777` tmp ancestors.

| Gate | Revision | Command | Result |
| --- | --- | --- | --- |
| `forge-work --lib` (incl. DLQ + `QuarantinePrecheck` tests) | `be9e74440` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib --quiet` | **PASS** — `229 passed; 0 failed` |
| `forge-work` (`publication` + `worker`, without `test-doubles`) | `be9e74440` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features "publication worker" --quiet` | **PASS** — `682 lib + 57 integration passed; 0 failed` |
| `forge-work` (`publication` + `worker` + `test-doubles`) | `be9e74440` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features "publication worker test-doubles" --quiet` | **PASS** — `682 lib + 57 integration passed; 0 failed` |
| `forge-postgres --lib` (incl. `PgDefectDlqStore` scripted-tx tests) | `be9e74440` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --lib --quiet` | **PASS** — `207 passed; 0 failed` |
| `forge-postgres` PG16 integration compile (`defect_dlq_postgres` + `schema_rollout`) | `be9e74440` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test defect_dlq_postgres --test schema_rollout --quiet` | **COMPILED / PG16-GATED IN POD** — `1 + 3` test harnesses compiled and returned early on `pg16_available()` (`NO_PG16_BINARIES` in offline pod; see §4 for host PG16 command) |
| `forge-host --lib` & `--all-targets` (incl. `defect_dlq` HTTP & `bdd_boot`) | `be9e74440` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --all-targets --quiet` | **PASS** — `96 lib + 30 integration/boot passed; 0 failed` |
| `forge-ci` (all targets, incl. `bdd_forge_ci_service`) | `be9e74440` | `cargo test --manifest-path src/rust/ci/Cargo.toml --offline --locked -p forge-ci --quiet` | **PASS** — `80 lib + 21 integration passed; 0 failed` |
| `forge-clients --all-features --lib` | `be9e74440` | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --all-features --lib --quiet` | **PASS** — `51 passed; 0 failed; 1 ignored` |
| `forge-scene` BDD (guardian Slices 1–6, publication, release, sagas, boot) | `be9e74440` | `TMPDIR=/var/tmp cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_branch_guardian --test bdd_branch_guardian_slice3 --test bdd_branch_guardian_slice5 --test bdd_branch_guardian_slice6 --test bdd_forge_work_publication --test bdd_release_source_promotion --test bdd_saga_happy_path --test bdd_saga_merge_pin_gen2 --test bdd_forge_postgres_boot --test bdd_forge_work_boot --test bdd_forge_work_worker_boot --test bdd_forge_workspace_proxy_handoff --quiet` | **PASS** — all 12 BDD targets green (`27 passed; 0 failed`) |
| `forge-k8s` SQL catalogue + downstream workspaces | `be9e74440` | `cargo test -p forge-k8s --test schema_apply_report` + `cargo check --workspace --all-targets` (`interfaces`, `applications`) | **PASS** — `schema_apply_report` `4 passed; 0 failed`; `interfaces` and `applications` compile cleanly |
| `forge-repo` guards (`check-workspaces`, `check-cargo-locks`, `check-core-layers`, `check-imports`, file-line limits, `rustfmt`) | `be9e74440` | `forge-repo check-workspaces/check-cargo-locks/check-core-layers/check-imports` + line-limit check + `rustfmt --edition 2021 --check` | **PASS** — `31` shipping packages, `392` lock identities, `0` core-layer errors, `0` `check-imports` errors/warnings in Slice 6 files, all modified/new Rust files `<= 999` lines, zero formatting diffs |

---

## 3. Retirement & `jenkins` Reference Audit

- **`jenkins_observer` / `jenkins_lifecycle` / `ForgeJenkinsPort`:** Zero live code or registration references remain in `src/rust/`. Only two historical comments remain (`src/rust/runtime/forge-work/publication/src/strict_json.rs:5` citing historical `work_jenkins_observer.py` parity, and `src/rust/runtime/forge-work/publication/src/trusted_delivery/config_and_ports.rs:228` noting `CiVerifierPort` replaced retired `ForgeJenkinsPort`).
- **`forge-publication-worker`:** Binary, `Cargo.toml` target, `DaemonKind::PublicationWorker`, boot composition, and `PublicationWorker::run_forever` poll loop are removed. Remaining references in `src/rust/` are strictly intentional:
  - `src/rust/infrastructure/forge-k8s/src/k3s/args.rs:593` & `tests/unit_contracts.rs:434`: `StopHostPostgresClients` `systemctl stop` list to stop any legacy host service unit during K3s cutover.
  - `src/rust/runtime/forge-work/publication/src/native_ci_proofs/mod.rs:515`: `ActivePublicationSelector` legacy host unit PID check.
  - `src/rust/runtime/forge-work/publication/src/publication/orchestration_tests/fixture.rs:31`: temp-directory prefix in unit test.
  - `src/rust/runtime/forge-postgres/src/boot/publication_composition.rs:4`: module doc comment documenting Slice 6 retirement.
- **Other `jenkins` strings in `src/rust/`:** Scoped to `forge-ci` / `forge-ci-common` (`forge-sdlc-jenkins-v4` profile string, historical event type names preserved by PR #165), persisted SQL/JSON wire compatibility keys (`jenkins_job`, `jenkins_instance`, `native_jenkins` module naming), and historical tests/UI labels — no live Jenkins observer, CLI port, or poll loop remains.

---

## 4. Host-Side Disposable PG16 Execution Note

Disposable PostgreSQL 16 server binaries (`initdb`, `postgres`, `psql`) are absent in this offline pod (`NO_PG16_BINARIES`; only `libpq5`/`libpq-dev` are installed). Both `defect_dlq_postgres` (claiming, lease expiry, stale-token rejection, reclaim, `verifying_high_order` precheck visibility, precheck failure re-open, budget-spent escalation to `unclaimed_pool` + atomic `FORGE_DEFECTS` outbox verification under `forge_event_relay`, peer takeover on `refs/heads/feature/grok`, and resolution) and `schema_rollout` compile cleanly under `--features test-support` and are ready for live execution at Muse's host PG16 gate:

```bash
FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test \
  --manifest-path src/rust/runtime/Cargo.toml --offline --locked \
  -p forge-postgres --features test-support \
  --test defect_dlq_postgres --test schema_rollout
```

---

Verdict: PASS
