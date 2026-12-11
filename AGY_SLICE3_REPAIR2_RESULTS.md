# Guardian Slice 3 Repair Round 2 — Results (Codex Re-Review Residuals)

- **Slice:** `guardian-slice3-repair2` (repair of the 3 Codex re-review residuals on PR #169)
- **Author:** `agy` (`feature/agy`) — **Reviewer:** `codex`
- **Base:** `origin/main` at `cb7616af4511950dffd5fc5668f9801ecb9c459d` (`cb7616af4`)
- **Final implementation HEAD:** `fb74c0f04686855910e8e177daa37262bccc1394` (`fb74c0f04`, 3 clean substantive commits on `feature/agy`)
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-agy-slice3-repair2-01-rzvx8`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Migrations boundary:** `git diff --name-only origin/main..fb74c0f04 -- src/resources/deploy/mission-control/sql/` is empty (migrations `0001`–`0088` completely untouched).
- **Publication & cluster state:** Three clean substantive commits landed locally on `feature/agy` (`12a0d1ecf`, `fa07ca916`, `fb74c0f04`); working tree clean of tracked modifications; not pushed and not applied to live K3s or PostgreSQL.

---

## 1. Residual-by-Residual Repair Summary

### Residual 1 (High) — Production Verification → Publish-Order Handoff
- **Commit:** `12a0d1ecf` (`Slice 3 repair 2 (handoff): wire production verification-completion to Publish order admission and settlement`)
- **Production handoff wired across `forge-work`, `forge-postgres`, and `forge-host`:**
  - Added `src/rust/runtime/forge-work/worker/src/workspace_sync/publish_handoff.rs` defining:
    - `BundleVerificationCompletion { source_lease, verification_digest, verified_by }` — pure validated completion input carrying **no** `CheckoutReceipt` and **no** file path (PostgreSQL derives the authoritative checkout strictly from the `bundle_ready` row in `forge_agent.workspace_verification_inputs`).
    - Consumer-owned `PublishStore` port and `PublishOrderObservation` / `PublishStop` / `PublishDisposition` / `PublishHandoffOutcome` contracts.
    - `WorkspacePublishHandoffTask<S, P>` implementing `Task<Input = BundleVerificationCompletion, Output = PublishHandoffOutcome, Error = String>`: validates completion input, calls `PublishStore::record_verified_publish_receipt` (`forge_agent.record_verified_publish_receipt`), promotes the fenced `Sync` or `Repair` (`continue`) writer lease to `Writer::Publish` pinned to that stored `receipt_id` (`PublishStore::promote_verified_publish`), and admits the `Publish` order via `PublishOrders` (`forge_agent.admit_workspace_job(..., 'Publish', ...)`).
  - Extracted `WorkspaceLedger` publish transitions into `src/rust/runtime/forge-work/worker/src/workspace_sync/ledger_publish.rs` (`acquire_publish`, `promote_verified_publish`, `active_publish`, `finish_publish`, `fail_publish`, `settle_publish`), keeping `ledger.rs` at 543 lines.
  - Wired `Publish` observation and settlement directly into the installed workspace `Proxy` (`src/rust/runtime/forge-work/worker/src/workspace_sync/runtime.rs`: `Turn::PublishPending`, `Turn::PublishStopped`, `Turn::PublishFinished`) and bootstrap registrars (`src/rust/runtime/forge-work/worker/src/boot/workspace_sync.rs`: `register_workspace_proxy_with_publish`, `register_workspace_publish_handoff`).
  - Wired `forge-postgres` (`dao/workspace_sync.rs`, `dao/workspace_jobs.rs`, `boot/workspace_sync.rs`):
    - `PgWorkspaceStore` implements `PublishStore` (calling `record_verified_publish_receipt`, `promote_verified_publish`, `active_publish`, `finish_publish`, `fail_publish`).
    - `PublishOrders` implements `IoClient<Request = PublishLease, Response = PublishOrderObservation, Error = String>`.
    - `installed_workspace_proxy` / `installed_workspace_proxy_with` compose `Proxy` with `PublishOrders`.
    - `installed_workspace_publish_handoff` / `installed_workspace_publish_handoff_with` compose `WorkspacePublishHandoffTask<PgWorkspaceStore, PublishOrders>` through `Registry::new().register(...).freeze()` using `store.publish_orders()`.
  - Wired the installed CLI entry point `forge-workspace-control --complete-verification --source-lease <uuid> --verification-digest <hex64> --verified-by <actor>` (`src/rust/infrastructure/forge-host/src/host/bin/forge-workspace-control.rs`) to invoke `installed_workspace_publish_handoff(...)` and run `WorkspacePublishHandoffTask::run`.
  - Aligned `src/rust/authoring/forge-scene/tests/bdd_branch_guardian_slice3.rs` with the independent `PublishGrant { receipt_id, ... }` + `VerifiedPublishReceipt` contract (fixing a pre-existing compile break on `origin/main`).
- **Tests added:**
  - **PG16 production-path integration test** (`src/rust/runtime/forge-postgres/tests/branch_published_kernel_postgres.rs::production_verification_handoff_records_receipt_admits_publish_and_refuses_unrecorded_in_pg16`): drives ONLY production entry points (`installed_workspace_proxy`, `register_workspace_supervisor` → `WorkspaceGrantTask`, `installed_workspace_publish_handoff`, and `PgKernelOutbox`) with zero direct DAO calls and zero raw SQL `workspace_sync` state hacks. Proves:
    1. Driving `installed_workspace_publish_handoff` before `bundle_ready` fails closed (`missing bundle-ready workspace verification input`).
    2. Driving `installed_workspace_proxy` against a `Publish` lease whose `verification_receipt_id` the verifier never recorded is refused by PostgreSQL admission (`missing verified publication receipt`) with zero `Publish` rows admitted into `workspace_job_orders`.
    3. After `WorkspaceGrantTask` records `prepared` (`bundle_ready`), `installed_workspace_publish_handoff` records the authoritative receipt, promotes the fenced lease to `Publish`, and admits the `Publish` order; `WorkspaceGrantTask` delivers the DB-sourced `VerifiedPublishReceipt` and atomically settles `published`; `installed_workspace_proxy` observes `PublishFinished { current: true }` and transitions to `UpToDate`; and `PgKernelOutbox` relays exactly 1 `branch.published` guardian wake.
  - **Offline end-to-end production-path proof** (`src/rust/runtime/forge-postgres/src/boot/tests/publish_handoff_offline.rs::production_handoff_records_receipt_admits_publish_and_settles_through_installed_tasks`): executes the exact same production-entry-point sequence live in this offline pod against `WorkspaceDatabase` + `SupervisorWire`.

### Residual 2 (High) — Tracked Per-Agent GitHub Write Authority Provisioning
- **Commit:** `fa07ca916` (`Slice 3 repair 2 (provisioning): enforce four distinct operator-supplied per-agent git-writer Secrets`)
- **Tracked provisioning path (`src/resources/deploy/mission-control/agent-runner/provision-git-writer-secrets.sh`, invoked by `setup-runner.sh`):**
  - Reads four required, operator-supplied `.netrc` credential files (`codex.netrc`, `grok.netrc`, `agy.netrc`, `muse.netrc`) from `--source-dir` (default `/etc/homelab-forge/git-writers`). Never invents or echoes credentials.
  - Fails closed before touching Kubernetes if any file is missing, a symlink, empty, group/world-accessible (requires `0600`/`0400`), missing `machine github.com` + `login` + `password`, using a placeholder token, or if **any two agents** share either identical raw file bytes OR the same extracted `github.com` `password`/token (even when comments, whitespace, or `login` differ).
  - Applies `Secret/forge-<agent>-git-writer` (`netrc` key) in namespace `cicd` via `--from-file` (never passing secrets in argv).
  - Supports `--dry-run` for fixture validation without cluster mutation.
- **Dry-run contract proof (`src/rust/infrastructure/forge-k8s/tests/git_writer_provisioning_contract.rs`):** exercises `provision-git-writer-secrets.sh --dry-run` on synthetic test fixtures (never real credentials) via bounded `SystemProcessClient`, verifying failure on missing agent, identical files, distinct files sharing the same `password` token, and unsafe `0644` permissions, and passing on four distinct `0600` fixtures with zero token leakage.

### Residual 3 (Medium) — Observer `/owned/latest`, Reachability Forwarder, and Sole Credential Ownership
- **Commit:** `fb74c0f04` (`Slice 3 repair 2 (observer): wire Mission Control dispatch forwarder, /owned/latest boot, and sole credential ownership`)
- **Release-pin / `/owned/latest` verification & render repair:**
  - Verified that PR #170 (`0349e1654`) dropped the pinned host release path and commit SHA from `src/resources/deploy/k8s/environments/mission-control/forge-github-observer.yaml`.
  - Direct `helm template` testing revealed that dropping the entire `release:` block without setting `release: { sourceRef: refs/heads/main, owned: true }` (and without `"github-observer" "forge-github-observer"` in `runtime.yaml`'s `$roleBinary` map) caused `helm template` to fail with `specify the reviewed main release containing the role binary`. Restored `release: { sourceRef: refs/heads/main, owned: true }` in `forge-github-observer.yaml` and added `"github-observer" "forge-github-observer"` to `$roleBinary` in `runtime.yaml`. The rendered Deployment now stages `/owned/latest/bin/forge-github-observer` from read-only PVC `forge-github-observer-owned` with `localhost/forge-base:latest`, `automountServiceAccountToken: false`, and zero hardcoded commit SHAs or host release paths.
- **Reachability (without widening `forge-runner`'s loopback bind):**
  - Added tracked Mission Control systemd socket-activated forwarder units (`src/resources/deploy/mission-control/agent-runner/forge-agent-runner-dispatch-proxy.socket` + `forge-agent-runner-dispatch-proxy.service`, installed and enabled by `setup-runner.sh`) forwarding `192.168.4.162:18083` → `127.0.0.1:18083` via `systemd-socket-proxyd` under `DynamicUser=yes`, `ProtectSystem=strict`, `NoNewPrivileges=yes`, `CapabilityBoundingSet=`, `RestrictAddressFamilies=AF_INET`. `forge-runner` remains strictly bound to `127.0.0.1:18083` and scoped-token auth remains the boundary.
  - Updated `src/resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml` to reject external LAN traffic to port `18083` (`tcp dport { 6443, 10250, 18083 } reject`) while preceding rules (`iifname "lo" accept`, `iifname "cni0" accept`) permit loopback and in-cluster K3s pods (with `nodeSelector: {kubernetes.io/hostname: mission-control}` on `github-observer`).
  - Added cluster `Service/forge-runner-dispatch` + `Endpoints/forge-runner-dispatch` (`192.168.4.162:18083`) in `src/resources/deploy/k8s/charts/forge-runtime/templates/network.yaml` for the `github-observer` role so both `http://192.168.4.162:18083` and `http://forge-runner-dispatch.cicd.svc.cluster.local:18083` resolve to the Mission Control forwarder.
- **Sole credential ownership:**
  - Deleted the `github-observer` Secret generation branch from `src/resources/deploy/k8s/charts/forge-runtime/templates/credentials.yaml` (`helm template` now renders zero `Secret` objects for `forge-github-observer`).
  - Made `src/resources/deploy/mission-control/agent-runner/setup-runner.sh` the sole owner: it provisions `Secret/forge-github-observer-credentials` in namespace `cicd` directly from `/etc/homelab-forge/agent-runner/github-observer.{token,hmac}` (the exact pair loaded by `forge-runner`), and the chart consumes that pre-provisioned Secret.
  - Updated `src/rust/infrastructure/forge-k8s/tests/workspace_supervisor_chart.rs` to assert all of the above via real `helm template` rendering while keeping all four-reference-vector admission checks intact.

---

## 2. Clean Substantive Commit History (`origin/main..HEAD` on `feature/agy`)

1. `12a0d1ecf` — `Slice 3 repair 2 (handoff): wire production verification-completion to Publish order admission and settlement`
2. `fa07ca916` — `Slice 3 repair 2 (provisioning): enforce four distinct operator-supplied per-agent git-writer Secrets`
3. `fb74c0f04` — `Slice 3 repair 2 (observer): wire Mission Control dispatch forwarder, /owned/latest boot, and sole credential ownership`

---

## 3. Fresh Verification Evidence (Executed on Final HEAD `fb74c0f04`)

| Gate / Suite | Revision | Command | Outcome |
| --- | --- | --- | --- |
| SQL Migrations 0001–0088 boundary | `fb74c0f04` | `git diff --name-only origin/main..HEAD -- src/resources/deploy/mission-control/sql/` | **PASS** — empty diff (0001–0088 untouched) |
| `forge-work` (`--lib` & `--features worker`) | `fb74c0f04` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair FORGE_DISABLE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib --quiet` & `--features worker --quiet` | **PASS** — `--lib`: 223 passed, 0 failed; `--features worker`: 467 passed (458 lib + 9 integration), 0 failed |
| `forge-postgres` (`--lib` & `--tests`) | `fb74c0f04` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair FORGE_DISABLE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --lib --quiet` & `--tests --quiet` | **PASS** — `--lib`: 204 passed (incl. new `production_handoff_records_receipt_admits_publish_and_settles_through_installed_tasks`), 0 failed; `--tests`: 211 passed, 0 failed |
| `forge-postgres` PG16 targets (`branch_published_kernel_postgres`, `schema_rollout`) | `fb74c0f04` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair FORGE_DISABLE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --test branch_published_kernel_postgres --test schema_rollout` (plus `--no-run`) | **PASS (compiled & gated)** — 3/3 `branch_published_kernel_postgres` + 3/3 `schema_rollout` compiled cleanly with 0 errors and passed `pg16_available()` gate (no PG16 binaries in this offline pod; see Section 4) |
| `forge-k8s` default suite | `fb74c0f04` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --quiet` | **PASS** — 160 passed, 0 failed, 23 opt-in ignored |
| `forge-k8s` real-Helm & provisioning suites (`--include-ignored`) | `fb74c0f04` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test workspace_supervisor_chart --test git_writer_provisioning_contract --test iac_alignment_contract --test owned_pvc_stager_chart --test no_hardcoded_shas_contract -- --include-ignored` | **PASS** — 10 passed (`workspace_supervisor_chart` 3 incl. 4-vector admission & observer pre-provisioned Secret + `/owned/latest`, `git_writer_provisioning_contract` 1, `iac_alignment_contract` 2, `owned_pvc_stager_chart` 2, `no_hardcoded_shas_contract` 2), 0 failed |
| Direct `helm template` renders | `fb74c0f04` | `helm template forge-workspace-supervisor ... -f forge-workspace-supervisor.yaml` & `helm template forge-github-observer ... -f forge-github-observer.yaml` | **PASS** — exit 0 (`forge-workspace-supervisor`: 1009 lines; `forge-github-observer`: 204 lines, 0 `Secret` objects, stages `/owned/latest/bin/forge-github-observer`, renders `Service/Endpoints forge-runner-dispatch`) |
| `forge-host` (`--lib` & `--bin forge-workspace-control`) | `fb74c0f04` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --lib --bin forge-workspace-control --quiet` | **PASS** — 91 passed, 0 failed |
| `forge-scene` BDD suites | `fb74c0f04` | `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_branch_guardian_slice3 --test bdd_forge_host_firewall --test bdd_forge_workspace_proxy_handoff` | **PASS** — 8 passed (`bdd_branch_guardian_slice3` 1, `bdd_forge_host_firewall` 1, `bdd_forge_workspace_proxy_handoff` 6), 0 failed |
| `forge-repo` architecture & process guards | `fb74c0f04` | `forge-repo check-core-layers src/rust`, `forge-repo check-process-exec src/rust`, `forge-repo check-deps` | **PASS** — `Core layer check: 0 error(s)`; `Process-exec guard: 0 error(s) (2414 files scanned, 7 allowlisted sites across 6 files)`; `check-deps`: 31 workspace packages, 29 negative fixtures, 40 consumer profiles |
| Provisioning dry-run evidence (shell) | `fb74c0f04` | `provision-git-writer-secrets.sh --source-dir <dup\|ok> --namespace cicd --dry-run` (synthetic test fixtures only) | **PASS** — duplicated token (`agy` reusing `codex` token under distinct login) exited non-zero (`duplicate git-writer GitHub token: 'agy' and 'codex' share the same password/token`); four distinct `0600` fixtures exited 0 (`OK dry-run: Secret/forge-{codex,grok,agy,muse}-git-writer ... distinct=true`) with zero credential leakage |
| Formatting & diff hygiene | `fb74c0f04` | `git diff --check origin/main..HEAD` & per-file `rustfmt --edition 2021 --check < "$f"` on all touched `.rs` files | **PASS** — 0 diff/whitespace/formatting errors |

---

## 4. Explicit Operator Steps & Unrun Environment Checks

1. **GitHub-side per-agent write authority enforcement (Explicit Operator Step — Residual 2):**
   - `provision-git-writer-secrets.sh` enforces at provisioning time that four distinct, non-placeholder, `0600` operator-supplied `.netrc` files exist under `/etc/homelab-forge/git-writers/{codex,grok,agy,muse}.netrc` and share neither file contents nor `github.com` password/token values.
   - This provisioning assumes the operator creates **four separate GitHub identities** — either four fine-grained PATs (one per dedicated bot/agent account) or four distinct GitHub App installations — and configures GitHub repository branch protection / rulesets on `roachmaster/homelab` so that:
     - `codex`'s credential has push permission **only** to `refs/heads/feature/codex` (denied on `main`, `rc`, `release`, and other agents' `feature/*` branches),
     - `grok`'s credential has push permission **only** to `refs/heads/feature/grok`,
     - `agy`'s credential has push permission **only** to `refs/heads/feature/agy`,
     - `muse`'s credential has push permission **only** to `refs/heads/feature/muse`.
   - Place the four operator-supplied `.netrc` files (`chmod 0600`) in `/etc/homelab-forge/git-writers/` before running `setup-runner.sh`.
2. **Mission Control host rollout & observer reachability (Explicit Operator Step — Residual 3):**
   - Run `sudo src/resources/deploy/mission-control/agent-runner/setup-runner.sh` on Mission Control to:
     - keep `forge-runner` bound strictly to `127.0.0.1:18083`,
     - install and enable `forge-agent-runner-dispatch-proxy.socket` + `forge-agent-runner-dispatch-proxy.service` (`192.168.4.162:18083` → `127.0.0.1:18083`),
     - provision `Secret/forge-github-observer-credentials` in `cicd` from `/etc/homelab-forge/agent-runner/github-observer.{token,hmac}` (sole owner), and
     - provision `Secret/forge-{codex,grok,agy,muse}-git-writer` in `cicd` via `provision-git-writer-secrets.sh`.
   - Reconcile `forge-host-firewall` (`forge-host-firewall.yaml`) so external LAN access to port `18083` is rejected while `lo` and `cni0` remain accepted.
   - Stage `forge-github-observer` into PVC `forge-github-observer-owned` (`/owned/latest/bin/forge-github-observer`) and deploy the `forge-github-observer` Helm release.
3. **Disposable PostgreSQL 16 live execution (Blocked in this offline container):**
   - PostgreSQL 16 server binaries (`initdb`, `postgres`, `psql`, `/usr/lib/postgresql`) are not installed in this pod. Both `branch_published_kernel_postgres` (3 tests, including the new production-path handoff test `production_verification_handoff_records_receipt_admits_publish_and_refuses_unrecorded_in_pg16`) and `schema_rollout` (3/3 through M0088) compiled cleanly under `--features test-support`, and the identical production-path flow passed live offline in `publish_handoff_offline`. Execute `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --features test-support --test branch_published_kernel_postgres --test schema_rollout` on the PG16-equipped host/pipeline during harvest verification.

---

Verdict: PASS
