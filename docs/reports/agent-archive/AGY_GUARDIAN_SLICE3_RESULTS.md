# Branch Guardian Slice 3 — Agent Self-Push and GitHub Ingress Results

- **Slice:** `slice-3-agent-self-push-and-github-ingress` (`docs/proposals/forge-branch-guardian-and-defects.md`)
- **Author:** `agy` (`feature/agy`) — **Reviewer:** `codex`
- **Base:** `feature/agy` reset onto `origin/main` at `a0dcc3ea198aeae2c1fda79688017dde7774aa70` (`a0dcc3ea1`)
- **Final implementation HEAD:** `cc40ec427` (six per-area commits on `feature/agy`, prior to this results commit)
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-agy-guardian-slice3-01-nvbrt`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Pre-existing results file:** None existed for Slice 3 at start (no prior Verdict line to delete). Session 2 resumed from Session 1's five committed per-area slices (`1d3f27e0a`..`44ffe2951`), completed an end-to-end audit, landed one hygiene commit (`cc40ec427`), and re-ran all gates fresh.
- **Publication & cluster state:** Committed locally on `feature/agy`; not pushed and not applied to live K3s or GitHub.

---

## 1. Per-Area Change List

### Area 1 — `workspace-job` publish & per-agent ref scoping (`1d3f27e0a`)
- Wired `FORGE_JOB_ACTION=publish` in `forge-workspace-job` (`src/rust/runtime/forge-work/worker/src/bin/forge-workspace-job.rs`, `workspace_sync/writer_task.rs`, `workspace_sync/pod_grant.rs`, `workspace_sync/writer_message.rs`, `workspace_sync/writer_observation.rs`) to `WorkspaceCheckout::publish_verified_ref` / `WorkspaceCheckout::publish_verified` (`workspace_sync/git_checkout.rs`).
- Enforced compiled-in per-agent refspec scoping via `canonical_agent_feature_ref(agent)` (`refs/heads/feature/(agy|codex|grok|muse)`): any publish attempt targeting another agent's feature ref or any upper branch (`main`, `rc`, `release`) returns `CheckoutError::CrossAgentRefRefused` locally before any Git inspection, receipt gate, or network call.
- Added `PublishGrant` receipt validation and `OrderPublishGate` so `FORGE_JOB_ACTION=publish` executes `--force-with-lease=refs/heads/feature/<agent>:<expected_oid>` only when backed by a valid verification receipt digest and exact matching `CheckoutReceipt`.
- Added offline bare-remote proof in `src/rust/runtime/forge-work/worker/src/workspace_sync/tests/publish_offline.rs` and updated `forge-host/src/host/workspace/supervisor/admission.rs` for the `WriterIntent::publish` field.

### Area 2 — Kernel `branch.published` event & outbox (`ef29e6e4d`)
- Extended `forge_work::event_delivery` (`DeliveryKind::BranchPublished`, `BranchPublishedEvent`, `GUARDIAN_STREAM = "FORGE_GUARDIANS"`, tier subjects `forge.guardian.{main,rc,release}.evaluate`) with strict JSON encoding/decoding and workspace-scope validation.
- Added `forge_work::branch_publish` (`build_branch_published_request`, `record_branch_published`) committing deterministic UUIDv5-deduplicated `(owner, repository, ref_name, after_oid)` records into `forge_kernel.{orchestrations,sub_events,outbox}` in one transaction so internal writer publishes and external observer wakeups collapse to a single `FORGE_GUARDIANS` outbox wakeup.
- Added `forge_postgres::dao::kernel_branch_publish` (`record_branch_published_in_tx`, `record_branch_published_pg`) over `PgKernelStore` + `PgKernelOutbox` under the `0083`/`0084` RLS transaction discipline, plus scripted SQL/outbox unit test and compiled PG16 integration target `src/rust/runtime/forge-postgres/tests/branch_published_kernel_postgres.rs`.

### Area 3 — `forge-github-observer` & front-door `git.github.event.ingest@1` (`b6c1218d9`)
- Added `forge_work::github_ingress` (`types.rs`, `hmac.rs`, `api.rs`, `service.rs`, `observer.rs`, `tests.rs`):
  - Constant-time `X-Hub-Signature-256` HMAC-SHA256 signing/verification and `MAX_GITHUB_INGEST_BYTES = 16 KiB` cap.
  - Transport-independent `GitHubObserver` supporting LAN-safe outbound ETag polling (`If-None-Match` / `304 Not Modified` emitting zero dispatches) and optional private-tunnel HMAC webhook translation (`X-Hub-Signature-256` + `X-GitHub-Delivery` UUID + 16 KiB cap).
  - `GitHubIngestService` converging onto `record_branch_published` in `PgKernelStore` / `MemoryKernelStore`.
- Wired `Forge-Destination: git.github.event.ingest` (`Forge-Contract-Version: 1`) strictly through `POST /forge/v1/dispatch` in `forge-host/src/host/runner/http/github_ingest.rs`, `runner/http.rs`, and `bin/forge-runner.rs` (405 + `Allow: POST` on non-POST, 404 on non-dispatch paths, 403 on wrong/missing bearer token or unsigned/wrong-HMAC signature, 400 on header/body variant mismatch, zero resource-per-task REST paths, zero public unauthenticated webhook endpoints).
- Added `forge-github-observer` binary (`src/rust/infrastructure/forge-host/src/host/bin/forge-github-observer.rs`, declared in `forge-host/Cargo.toml`) using `IoClient` ports with zero inbound HTTP listeners.

### Area 4 — K3s writer credential confinement & GitHub `gitCidrs` (`400bcd19e`)
- Mounted `forge-workspace-git-writer` (`.netrc`, `0444`, read-only at `/home/forge`) strictly in the immutable `forge-<agent>-writer` `PodTemplate` (`charts/forge-runtime/templates/_workspace-writer.tpl`) and updated `workspace-writer-admission.yaml` and `workspace-pod-admission.yaml` ValidatingAdmissionPolicies to allow `publish` action while explicitly denying `forge-workspace-git-writer` mounts on coverage, proxy, and workbench pods.
- Populated `workspaceSupervisor.gitCidrs` in `environments/mission-control/forge-workspace-supervisor.yaml` with official GitHub HTTPS IPv4 ranges (`140.82.112.0/20`, `192.30.252.0/22`) and added render-time guards in `workspace-writer-network.yaml` rejecting `0.0.0.0/0` and private/RFC1918 CIDRs.
- Added `github-observer` build role to `charts/forge-runtime-build/templates/job.yaml`.
- Left `charts/forge-agent-coverage` LLM `implement` pod templates untouched in credential terms; expanded `src/rust/infrastructure/forge-k8s/tests/workspace_supervisor_chart.rs` to assert writer-only `forge-workspace-git-writer` confinement, GitHub TCP 443 egress, unsafe-CIDR rejection, and zero Git secrets/GitHub egress in rendered `agy` and `grok` `coverage-implement` manifests.

### Area 5 — Capability-voiced `forge-scene` BDD (`44ffe2951`)
- Added `src/rust/authoring/forge-scene/features/branch_guardian_slice3.feature` (5 scenarios, no `Background:`, capability-voiced `Given`s) and `src/rust/authoring/forge-scene/tests/bdd_branch_guardian_slice3.rs` covering:
  1. Verified writer self-push against a local bare remote + `branch.published` kernel outbox delivery.
  2. Unverified writer publish without a receipt leaving the bare remote untouched.
  3. Cross-agent (`refs/heads/feature/codex`) and upper-branch (`refs/heads/main`) refusal with zero Git subprocess calls.
  4. ETag polling (`200` + `304`) with internal-publish deduplication.
  5. Unsigned and wrong-HMAC `git.github.event.ingest@1` rejection with zero kernel outbox rows written.

### Area 6 — Hygiene & audit polish (`cc40ec427`)
- Declared `#[path = "tests/publish_offline.rs"] mod publish_offline;` directly in `workspace_sync/writer_task.rs` so `forge-repo check-imports` reports zero diagnostics across all Slice 3 files.
- Reserved `release-publish.token` in `forge-runner.rs` when loading `github-observer.token` so the two scoped runner credentials cannot collide.
- Formatted all Slice 3 Rust files with `rustfmt --edition 2021`.

---

## 2. Offline Proof & Acceptance Gate Outcomes

All gates below were executed fresh against `cc40ec427` on `rustc 1.97.1` / `cargo 1.97.1` / `helm v4.3.2+g8346aaa` (`--offline --locked`):

| Gate / Proof | Command | Outcome |
| --- | --- | --- |
| **Offline bare-remote publish & cross-agent refusal proof** (`forge-work` `workspace_sync`) | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features worker workspace_sync` | **PASS** — 21 passed, 0 failed (`bare_remote_writer_publish_enforces_receipt_gate_and_pushes_agent_branch` proves no-receipt ⇒ no push and valid receipt ⇒ pushes `refs/heads/feature/agy` to local bare remote; `cross_agent_and_upper_branch_publish_attempts_fail_locally_before_any_network_call` proves zero Git invocations for foreign/upper refs) |
| `forge-work` `branch_publish` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features worker branch_publish` | **PASS** — 3 passed, 0 failed (`branch.published` outbox commit, single relay delivery, observer echo deduplication, workspace-scope refusal, upper-tier routing) |
| `forge-work` `event_delivery` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features worker event_delivery` | **PASS** — 8 passed, 0 failed |
| `forge-work` `github_ingress` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features worker github_ingress` | **PASS** — 3 passed, 0 failed (ETag 304/200, HMAC signing/verification, 16 KiB cap, webhook translator) |
| `forge-work` CLI test & binary check | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features worker --test workspace_job_cli_offline` + `cargo check ... --bin forge-workspace-job` | **PASS** — 1 passed, 0 failed; `forge-workspace-job` compiles cleanly |
| `forge-postgres` kernel outbox & PG16 target compile | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres dao::kernel_branch_publish` + `cargo test ... -p forge-postgres --features test-support --test branch_published_kernel_postgres --no-run` | **PASS** — 1 passed, 0 failed (scripted `PgKernelStore` + `PgKernelOutbox` single-tx commit & drain); PG16 integration binary compiles cleanly |
| `forge-host` front-door HTTP, supervisor & binaries | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --no-default-features --features host runner::http` + `workspace::supervisor` + `cargo check ... --bin forge-github-observer --bin forge-runner` | **PASS** — `runner::http`: 19 passed, 0 failed (including `github_event_ingest_enforces_front_door_contract_hmac_and_deduplicates_with_internal_publish` & `load_github_observer_credentials_enforces_paired_secret_and_no_token_collision`); `workspace::supervisor`: 12 passed, 0 failed; both binaries compile cleanly |
| `forge-k8s` default suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s` | **PASS** — 153 passed, 0 failed, 21 opt-in ignored |
| `forge-k8s` real-Helm supervisor & IaC contracts | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test workspace_supervisor_chart --test iac_alignment_contract --test no_hardcoded_shas_contract -- --include-ignored` | **PASS** — 6 passed (2 + 2 + 2), 0 failed (proves `forge-workspace-git-writer` confined to writer `PodTemplate`, GitHub TCP 443 CIDRs rendered, unsafe CIDRs rejected, and zero Git credentials/GitHub egress in `forge-agent-coverage` `implement` pods) |
| `forge-scene` BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_branch_guardian_slice3 --test bdd_agent_proxy_git` | **PASS** — `bdd_branch_guardian_slice3`: 1 passed (5 capability-voiced scenarios, no `Background:`); `bdd_agent_proxy_git`: 12 passed, 0 failed |
| `forge-repo check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers` | **PASS** — `Core layer check: 0 error(s)` |
| `forge-repo check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec` | **PASS** — `Process-exec guard: 0 error(s) (2415 files scanned, 7 allowlisted sites across 6 files)` |
| `forge-repo` dependency, lock, workspace & import guards | `check-deps`, `check-cargo-locks src/rust`, `check-workspaces src/rust`, `check-imports` (Slice 3 files), `git diff --check` | **PASS** — 31 shipping packages, 392 distinct lock identities, 0 Slice 3 import diagnostics, 0 whitespace errors, 0 `.sh` files under `src/resources/deploy/k8s/`, 0 `unsafe` blocks, all modified/added `.rs` files `< 999` lines (max 881) |
| Direct `helm template` render | `helm template forge-workspace-supervisor src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-workspace-supervisor.yaml` | **PASS** — exit 0 |

---

## 3. Not Run and Why

- **Disposable PostgreSQL 16 execution of `branch_published_kernel_postgres`:** No `postgres`/`initdb` binary is installed in this offline pod. The test target was compiled (`--features test-support --no-run`) and the identical SQL/outbox transaction path was verified via the scripted `PgKernelStore` + `PgKernelOutbox` unit test (`dao::kernel_branch_publish`) and `MemoryKernelStore` + `OutboxRelay` harness; live PG16 execution belongs to the protected main/RC backend pipeline.
- **Live K3s Helm apply, live `forge-ws-*` push to GitHub, and GitHub Rulesets configuration for `main`/`rc`/`release`:** Offline agent pod with no cluster RBAC or GitHub admin credentials; rollout and GitHub Ruleset configuration are performed by the operator/Muse after review.
- **Unrelated `#[ignore]` tests in `forge-k8s` (18 remaining outside the 3 contract targets run above):** Require live K3s (`FORGE_K8S_LIVE_SMOKE=1`), protected JetStream, or charts outside Slice 3.
- **Out-of-scope slices:** `branch_guardian` FSM (Slice 4), `rc`/`release` promotion (Slice 5), `FORGE_DEFECTS` DLQ and retiring `forge-publication-worker` (Slice 6) were intentionally not modified.

---

## 4. Working Tree Hygiene

- All Slice 3 edits and this results file are committed on `feature/agy` with zero modified or staged tracked files. Pre-existing untracked historical `*_RESULTS.md` files from earlier jobs on the shared PVC were left untouched.

Verdict: PASS
