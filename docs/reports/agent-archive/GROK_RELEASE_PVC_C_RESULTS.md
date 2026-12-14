# Release PVC Sub-Slice C — Orchestrator Restart Results

- **Slice:** `release-pvc-C-orchestrator-restart` (`docs/proposals/forge-release-pvc-and-orchestrator.md`, section 4)
- **Author:** `grok` (`feature/grok-release-pvc-c`) — **Reviewer:** `agy`
- **Base:** `origin/main` at `7aa7b0168` (merge of PR #165). Sub-slice B is PR #164. Sub-slice A is PR #156.
- **Implementation HEAD:** `4edab6f97` (four commits, prior to this results commit)
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-grok-release-pvc-c-01-lzs98`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Pre-existing results file:** None existed at start (no prior Verdict line to delete).
- **Publication and cluster state:** Committed locally on `feature/grok-release-pvc-c`. Not pushed. No cluster apply and no live restart.

---

## 1. Per-area change list

### Commit 1 — JetStream consumer (`0926edeb8`)

- `FORGE_ORCHESTRATOR` stream on `forge.orchestrator.restart.>`, durable consumer `forge-release-orchestrator`.
- `PullClient` accepts that stream. `configure` creates the stream and consumer with the release stream.
- `FORGE_DEFECTS` subjects include `forge.defects.release.*`.

### Commit 2 — `forge-release-orchestrator` (`ee6ebf365`)

- Library `runtime_release/orchestrator.rs` over three `IoClient` ports: Deployment restart and readiness watch, owned-pointer revert and prune (`FsOps`, no shell), and `FORGE_DEFECTS` filing.
- Order is `pg-proxy`, `event-relay`, `ci`, `branch-guardian`, `source-agent`, `mcp`, `portal`. A role waits while any earlier role is still pending.
- `abi_epoch` increments release `pg-proxy` with `event-relay`, and `portal` with `source-agent`, together: both restart before either readiness watch. The first wave, with no prior activation, stays sequential.
- Readiness watch carries `RELEASE_RESTART_BOUND` (1 second). Success settles `Activated` and prunes versions other than the target and `from_version`. Failure reverts `/owned/latest` onto `/owned/previous`, restarts onto that slice, watches again inside the same bound, and files one `forge.defects.release.<role>` record with `failed_tier = release`.
- Unknown role or deployment is refused before any port call. The broker payload is the 10-field `release.service.restart_request@1` contract from sub-slice B.
- Binary patches `kubectl.kubernetes.io/restartedAt` and polls Deployment status through the mounted service-account token. It batch-pulls one wave, drives it, and acks a delivery only after that role is no longer pending.

### Commit 3 — charts and Mission Control overlays (`2991fd4c0`)

- `templates/release-orchestrator.yaml` is the only chart that grants `apps` `deployments` `get`/`patch`/`watch`. One Role and RoleBinding per consuming namespace (`mission-control`, `cicd`, `database`), subject the `cicd` ServiceAccount. The ServiceAccount token is mounted only on this Deployment. Service pods stay `automountServiceAccountToken: false`.
- Owned boot (`release.owned: true`) copies `/owned/latest/bin/<role binary>` and `/owned/latest/lib` into the read-only `emptyDir` `/opt/forge/runtime`, mounts `forge-<role>-owned` at `/owned`, and sets portal `FORGE_PORTAL_WEB=/owned/latest/web/portal`. Commit annotations are omitted when no commit is set.
- Mission Control `forge-portal.yaml`, `forge-mcp.yaml`, `forge-source-agent.yaml`, and `forge-pg-proxy.yaml` select `release.owned: true` from `refs/heads/main` and drop the legacy release `binaryPath` and commit.
- The runtime-build chart builds `forge-release-orchestrator`.
- The ignored node-mount render still injects the legacy path with Helm `--set`, so that fixture can keep exercising the non-owned branch.

### Commit 4 — forge-scene BDD (`4edab6f97`)

- `features/release_pvc_orchestrator.feature` has three capability-voiced scenarios: dependency order, readiness activation without revert, and startup failure that reverts `latest` and files one release defect. Wired from `bdd_release_pvc_distribution.rs` with scripted `IoClient` doubles.

---

## 2. Acceptance gates

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | **PASS** — 7 passed, 0 failed |
| Orchestrator binary compiles | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | **PASS** — binary built, 0 tests, 0 failed |
| Chart RBAC and overlay contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | **PASS** — 2 passed, 0 failed |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | **PASS** — 168 passed, 0 failed, 22 opt-in ignored |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | **PASS** — 4 passed, 0 failed |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | **PASS** — 4 passed, 0 failed (publisher, stager, distribution, and the three orchestrator scenarios) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | **PASS** — 222 passed, 0 failed |
| No legacy release hostPath in the scoped manifests | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | **PASS** — no matches (exit 1) |
| No hardcoded 40-hex commit in the scoped manifests | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | **PASS** — no matches (exit 1) |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal`, `forge-mcp`, `forge-source-agent`, `forge-pg-proxy`, plus portal and pg-proxy with the stager sidecar enabled | **PASS** — exit 0. Orchestrator render is 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment. Owned renders use `stage-owned-release` and `forge-<role>-owned`. Rendered manifests contain no `/opt/homelab-forge/releases` mount. |
| `forge-repo check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | **PASS** — `Core layer check: 0 error(s)` |
| `forge-repo check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | **PASS** — `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` on the implementation diff before commit | **PASS** — exit 0 |

`localhost/forge-base:latest` remains the base image. Third-party tags such as `docker.io/library/haproxy:3.2-alpine` are unchanged. The non-owned helper in `_helpers.tpl` and `charts/forge-native-ci` still name the legacy release directory for claim, preview, and native CI renders. Those files are outside the acceptance grep.

---

## 3. Operator steps not run

This pod did not apply charts, create PVCs, publish a release, or restart a Deployment.

1. Build `forge-release-orchestrator` with the runtime-build role `release-orchestrator` and publish it at `/global-release/latest/bin/forge-release-orchestrator`.
2. Install the orchestrator release in `cicd` from `environments/mission-control/forge-release-orchestrator.yaml`. Create the NATS secret `forge-jetstream-orchestrator` and run JetStream topology configuration so `FORGE_ORCHESTRATOR` and `FORGE_DEFECTS` exist.
3. On the Mission Control node, the orchestrator hostPath `/var/lib/forge-release/owned/<role>` (override with `orchestrator.ownedHostRoot`) must be the directory that backs `forge-<role>-owned`. The orchestrator is the only pod allowed to rewrite `latest`, and it cannot mount another namespace's PVC. Service pods still mount that PVC at `/owned`.
4. Apply the owned Mission Control overlays only after that directory alignment. The protected rollout stays a separate operator step.

---

## 4. Resume verification

The Verdict line on the results commit was deleted at the start of this pass. The implementation commits were already on `feature/grok-release-pvc-c`. These gates were re-run offline against that tree. No chart was applied and no Deployment was restarted.

| Gate | Re-run outcome |
| --- | --- |
| Orchestrator unit tests | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out` |
| Orchestrator binary | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| Chart RBAC contract | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| `forge-k8s` suite | **PASS** — 168 passed, 0 failed, 22 ignored |
| JetStream topology | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out` |
| forge-scene BDD | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| `forge-work` lib | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| Legacy release hostPath grep | exit 1, no matches |
| 40-hex commit grep | exit 1, no matches |
| Helm render | exit 0 for the orchestrator, portal, mcp, source-agent, and pg-proxy. Stager sidecars rendered with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, and the dispatch and NATS secrets. Orchestrator documents: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment. Owned renders contain `stage-owned-release` and `forge-<role>-owned`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |

---

## 5. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:24:51Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c`. No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `CARGO_HOME=/workspace/coverage/cargo` and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | **PASS** — 168 passed, 0 failed, 22 ignored |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal`, `forge-mcp`, `forge-source-agent`, `forge-pg-proxy`, plus portal and pg-proxy with `ownedRelease.stager.enabled=true` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment. Owned renders contain `stage-owned-release` and `forge-<role>-owned`. Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` | exit 0 |

---

## 6. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:26:50Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c`. No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `CARGO_HOME=/workspace/coverage/cargo` and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | included in the `forge-k8s` suite (`tests/release_orchestrator_chart.rs`) | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.32s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal`, `forge-mcp`, `forge-source-agent`, `forge-pg-proxy`, plus portal and pg-proxy with `ownedRelease.stager.enabled=true` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned`. Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` before this results edit | exit 0 |

---

## 7. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:31:11Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c`. No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (sum of the per-target `test result` lines) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.33s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal`, `forge-mcp`, `forge-source-agent`, `forge-pg-proxy`, plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret`, and `natsSecret` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned portal render contains `stage-owned-release`, `/owned/latest/bin/forge-ide-web-host`, and `forge-portal-owned`. Stager render contains `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` before this results edit | exit 0 |

---

## 8. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:34:16Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `52e34d807`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (sum of the per-target `test result` lines) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.32s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret`, and `natsSecret` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned portal render contains `stage-owned-release`, `/owned/latest/bin/forge-ide-web-host`, and `forge-portal-owned`. Stager render contains `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` before this results commit | exit 0 |

---

## 9. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:39:44Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `9b39c2f80`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.01s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (sum of the per-target `test result` lines) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-stager-dispatch`, and `natsSecret=forge-stager-nats` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` before this results commit | exit 0 |

---

## 10. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:43:05Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `b890d7bba`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.36s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-service-stager-dispatch`, and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` before this results commit | exit 0 |

---

## 11. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:46:28Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `089b56aab`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-service-stager-dispatch`, and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` before this results commit | exit 0 |

---

## 12. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (`2026-12-11T14:50:15Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `250511cf7`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-service-stager-dispatch`, and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check` before this results commit | exit 0 |

---

## 13. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (gates began `2026-12-11T14:55:26Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `79d82e671`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-service-stager-dispatch`, and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check origin/main...HEAD` and `git diff --check` before this results commit | exit 0 |

---

## 14. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (gates began `2026-12-11T14:59:43Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `d5009f853`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.65s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.25s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-service-stager-dispatch`, and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check origin/main...HEAD` and `git diff --check` before this results commit | exit 0 |

---

## 15. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (gates began `2026-12-11T15:03:35Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `fbbf7724b`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.86s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-service-stager-dispatch`, and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check origin/main...HEAD` and `git diff --check` before this results commit | exit 0 |

---

## 16. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (gates began `2026-12-11T15:07:36Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `ecbd7a541`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.28s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template` of `forge-release-orchestrator` (`-n cicd`), `forge-portal` (`-n mission-control`), `forge-mcp` (`-n mission-control`), `forge-source-agent` (`-n mission-control`), `forge-pg-proxy` (`-n database`), plus portal and pg-proxy with `ownedRelease.stager.enabled=true`, `dispatchOrigin=https://runner.mission-control.internal`, `dispatchSecret=forge-service-stager-dispatch`, and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check origin/main...HEAD` before this results edit, and `git diff --check` before this results commit | exit 0 |

---

## 17. Verdict cleared and gates re-run

The Verdict line was deleted at the start of this pass (gates began `2026-12-11T15:11:32Z`, host `forge-grok-release-pvc-c-01-lzs98`). Implementation commits through `4edab6f97` were already on `feature/grok-release-pvc-c` (results HEAD before this record: `d32725446`). No chart was applied and no Deployment was restarted. Toolchain: `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`. Cargo used `PATH=/usr/local/cargo/bin`, `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`, `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target`, and `--offline --locked`.

| Gate | Command | Outcome |
| --- | --- | --- |
| Orchestrator unit tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::orchestrator -- --test-threads=8` | `test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 79 filtered out; finished in 0.00s` |
| Orchestrator binary | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-release-orchestrator -- --test-threads=1` | `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| Chart RBAC contract | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_orchestrator_chart -- --test-threads=8` | `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` |
| `forge-k8s` suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | exit 0. **168 passed, 0 failed, 22 ignored** (39 targets) |
| JetStream topology | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --features jetstream --lib jetstream::tests -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s` |
| forge-scene BDD | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | `test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.33s` (includes `pvc_orchestrator::release_orchestrator_orders_restarts_watches_readiness_and_rolls_back`) |
| `forge-work` lib | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s` |
| Legacy release hostPath grep | `git grep -n '/opt/homelab-forge/releases' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| 40-hex commit grep | `git grep -nE '[0-9a-f]{40}' -- src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml src/resources/deploy/k8s/environments/mission-control/forge-*.yaml` | exit 1, no matches |
| Helm render | `helm template forge-release-orchestrator src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-release-orchestrator.yaml`; the same chart for `forge-portal`, `forge-mcp`, and `forge-source-agent` (`-n mission-control`) and `forge-pg-proxy` (`-n database`); portal and pg-proxy again with `--set ownedRelease.stager.enabled=true --set ownedRelease.stager.dispatchOrigin=https://runner.mission-control.internal --set ownedRelease.stager.dispatchSecret=forge-service-stager-dispatch` and `natsSecret=forge-jetstream-release-portal` / `forge-jetstream-release-pg-proxy` | exit 0. Orchestrator: 1 ServiceAccount, 3 Roles, 3 RoleBindings, 1 Deployment (`get`/`patch`/`watch` on `apps` `deployments` in `mission-control`, `cicd`, and `database`). Owned renders contain `stage-owned-release` and `forge-<role>-owned` (`forge-portal-owned` boots `/owned/latest/bin/forge-ide-web-host`, `forge-mcp-owned` boots `forge-mcp-db`, `forge-source-agent-owned` boots `forge-agent`, `forge-pg-proxy-owned` boots `forge-pg-proxy`). Stager renders contain `release-stager`. No rendered manifest contains `/opt/homelab-forge/releases`. |
| `check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | `Core layer check: 0 error(s)` |
| `check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | `Process-exec guard: 0 error(s) (2410 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace | `git diff --check origin/main...HEAD` and `git diff --check` before this results commit | exit 0 |

Verdict: PASS
