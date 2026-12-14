# Release PVC Sub-Slice B — Owned PVC Stager Results

- **Slice:** `release-pvc-B-owned-pvc-stager` (`docs/proposals/forge-release-pvc-and-orchestrator.md`)
- **Author:** `agy` (`feature/agy`) — **Reviewer:** `codex`
- **Base:** `feature/agy` attached to `origin/main` at `51e1c1420d7ba684998b1c27c599a15aa525cd44` (`51e1c1420`)
- **Final implementation HEAD:** `739fd0f69` (five per-area commits on `feature/agy`, prior to this results commit)
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-agy-release-pvc-b-01-z7km2`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Pre-existing results file:** None existed at start (no prior Verdict line to delete).
- **Publication & cluster state:** Committed locally on `feature/agy`; not pushed and not applied to live K3s or PostgreSQL.

---

## 1. Per-Area Change List

### Commit 1 — `forge-work` staging & fetch contracts (`2d08dcc3c`)
- Extended `src/rust/runtime/forge-work/src/event_delivery.rs` with `ORCHESTRATOR_STREAM = "FORGE_ORCHESTRATOR"`, `ORCHESTRATOR_RESTART_PREFIX = "forge.orchestrator.restart"`, `ServiceRestartRequestEvent`, and `DeliveryKind::ServiceRestartRequest` (`kind = "release.service.restart_request@1"`, subject `forge.orchestrator.restart.<service_role>`, strict 10-field JSON validation and round-trip codec).
- Added `src/rust/runtime/forge-work/src/release_staging.rs` (exported via `src/rust/runtime/forge-work/src/lib.rs`) implementing:
  - `request_service_restart` (`release.service.restart_request`, principal `forge_service_stager`): idempotently commits a `LifecycleKind::ReleasePromotion` orchestration row, content-addressed `ArtifactBlob`, and `FORGE_ORCHESTRATOR` outbox wakeup in one kernel store transaction (deterministic UUIDv5 identity, 409 conflict on payload mismatch).
  - `serve_artifact_fetch_chunk` (`release.artifact.fetch`, principal `forge_mac_node`): verifies `manifest.json` against `manifest_sha256`, enforces strict role-slice scoping, verifies artifact SHA-256 against the manifest, and serves bounded RFC-4648 base64 chunks (`<= 512 KiB`) with per-chunk and full-artifact SHA-256 digests.

### Commit 2 — `forge-service-stager` library & sidecar binary (`7eac7d4ab`)
- Added `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager.rs` (exported from `distribution.rs`) and unit suite `stager_tests.rs`:
  - `OwnedPvcStager<F: FsOps>`: acquires claim-local `.stager.lock`, validates the `FORGE_RELEASES` `release.bundle.publish@1` announcement, verifies `manifest.json` SHA-256 against `announcement.manifest_sha256`, validates `abi/abi.json` compatibility (`schema_version`, `abi_epoch`, `min_compatible_abi_epoch`, wire contracts), and pre-verifies **every** artifact in the role's slice against `manifest.artifacts` **before** writing anything under `/owned` (tampered, corrupt, or missing global artifacts are refused with zero `/owned` mutation).
  - Stages verified files into `/owned/staged/<version>/` (setting `0755` on `bin/*`), performs full read-back SHA-256 verification (cleaning up `staged/` on local corruption without touching `versions/`, `previous`, `latest`, or `active.json`), fsyncs and atomically renames to `/owned/versions/<version>/`, rotates `/owned/previous -> versions/<prev>` and `/owned/latest -> versions/<version>` (with `/owned/active.json -> latest/active.json`), then emits `release.service.restart_request@1` over a typed `IoClient` port and journals `.restart-requested/<version>`.
  - `GlobalPvcArtifactSource<F>` for Mission Control read-only `/global-release` mounts and `RemoteArtifactFetchSource<C>` for cross-node `mac-mini` streaming over `release.artifact.fetch@1` (verifying every chunk digest, offset progression, total length, and reassembled artifact digest).
  - `consume_one_release_delivery`: pulls durable deliveries from `FORGE_RELEASES` (`forge.releases.ready`) via `PullClient` and executes `AcknowledgeClient` **only** after staging and durable restart-request confirmation succeed.
- Added `src/rust/infrastructure/forge-k8s/src/bin/forge-service-stager.rs`: production sidecar binary supporting both `local-pvc` and `remote-fetch` (`mac-mini`) modes over `SystemFsClient`, `JetStreamSession`, and HTTPS `ureq` dispatch (zero raw subprocess spawns).

### Commit 3 — `forge-host` front-door dispatch routes (`e73b00b3d`)
- Added `src/rust/infrastructure/forge-host/src/host/runner/http/release_staging.rs` (`ServiceStagerIngress` with `service-stager.token`, `ReleaseArtifactFetchIngress` with `mac-node-artifact-fetch.token`) and wired both destinations exclusively on `POST /forge/v1/dispatch` in `http.rs` and `bin/forge-runner.rs` (403 on wrong/missing bearer token, 404 on non-canonical path, 405 + `Allow: POST` on non-POST, 400 on malformed/cross-role request, 409 on integrity or payload conflict, 202 on restart-request durable commit, 200 on verified fetch chunk; non-colliding scoped token loaders).
- Added loopback HTTP integration suite `src/rust/infrastructure/forge-host/src/host/runner/http/tests/release_staging.rs` and updated existing test `Services` literals.

### Commit 4 — K8s charts & real-Helm contracts (`d393644b2`)
- Extended `src/resources/deploy/k8s/charts/forge-runtime/values.yaml` and added `templates/owned-release-claims.yaml` plus Mission Control overlay `src/resources/deploy/k8s/environments/mission-control/forge-owned-release-claims.yaml`:
  - Renders per-service `forge-<role>-owned` PVCs (`storageClassName: forge-workspace-local`, `ReadWriteOnce`, `helm.sh/resource-policy: keep`) for all **seven** consuming services: `portal` (`mission-control`), `mcp` (`mission-control`), `source-agent` (`mission-control`), `ci` (`cicd`), `pg-proxy` (`database`), `event-relay` (`cicd`), and `branch-guardian` (`cicd`).
  - Renders the read-only `database` PV projection (`PersistentVolume` `forge-database-global-release-ro` with `ReadOnlyMany` + `nodeAffinity: mission-control`, `PersistentVolumeClaim` `database/forge-release-binaries-ro`, and `ValidatingAdmissionPolicy` + `ValidatingAdmissionPolicyBinding` `forge-global-release-readonly-projection` prohibiting non-`readOnly` mounts of global release claims outside the `cicd` Release Publisher Job).
- Extended `charts/forge-runtime/templates/runtime.yaml` with optional `release-stager` sidecar (`ownedRelease.stager.enabled: true`) preserving `automountServiceAccountToken: false`, `localhost/forge-base:latest` (`imagePullPolicy: Never`), `readOnlyRootFilesystem: true`, mounting `forge-<role>-owned` RW at `/owned` (RO in `forge` container) and global release RO at `/global-release` (`forge-release-binaries-ro` for `pg-proxy`, `forge-release-binaries` + `forge-release-web` for `portal`).
- Added `service-stager` target to `charts/forge-runtime-build/templates/job.yaml` and `charts/forge-runtime-build/values.yaml`.
- Added `src/rust/infrastructure/forge-k8s/tests/owned_pvc_stager_chart.rs` exercising static and real-Helm rendering of all 7 owned PVCs, the `database` RO projection + VAP, and `release-stager` sidecar on `portal` and `pg-proxy`.

### Commit 5 — Capability-voiced `forge-scene` BDD (`739fd0f69`)
- Added `src/rust/authoring/forge-scene/features/release_pvc_stager.feature` (4 capability-voiced scenarios, no `Background:`) and `src/rust/authoring/forge-scene/tests/release_pvc_stager/stager.rs`, wired into `src/rust/authoring/forge-scene/tests/bdd_release_pvc_distribution.rs` following sub-slice A's `release_pvc_publisher/pvc.rs` pattern:
  1. Verified global release stages into `/owned/versions/<version>`, rotates `/owned/previous` and `/owned/latest` before emitting `release.service.restart_request@1` into `MemoryKernelStore` + `OutboxRelay` (`FORGE_ORCHESTRATOR` / `forge.orchestrator.restart.portal`), and acknowledges `FORGE_RELEASES`.
  2. Tampered global artifact is refused before any `/owned` mutation (byte-for-byte identical directory tree snapshot), emits zero restart events, and leaves the `FORGE_RELEASES` delivery unacknowledged.
  3. Cross-node `mac-mini` streams verified multi-chunk bytes via `release.artifact.fetch@1`, rotates `/owned/latest`, emits one orchestrator restart event, and acknowledges the delivery.
  4. Lost restart-request confirmation replays idempotently on `FORGE_RELEASES` redelivery without duplicating the orchestrator event.

---

## 2. Acceptance Gate Outcomes (Executed Fresh on `739fd0f69`)

| Gate / Proof | Command | Outcome |
| --- | --- | --- |
| `forge-k8s` full default suite (includes `stager` unit suite: 5/5) | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s` | **PASS** — 159 passed, 0 failed, 22 opt-in ignored |
| Real-Helm owned PVC, database RO projection, IaC alignment, no-hardcoded-SHAs, publisher, pod hygiene & workbench contracts | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test owned_pvc_stager_chart --test iac_alignment_contract --test no_hardcoded_shas_contract --test release_publisher_chart --test pod_hygiene_chart_contract --test workbench_and_proxy_staging_contract -- --include-ignored` | **PASS** — 13 passed (2 + 2 + 2 + 2 + 3 + 2), 0 failed |
| Direct `helm template` render | `helm template forge-owned-release-claims src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-owned-release-claims.yaml` | **PASS** — exit 0 |
| `forge-service-stager` & `forge-runner` binary compilation | `cargo check ... -p forge-k8s --bin forge-service-stager` & `cargo check ... -p forge-host --no-default-features --features host --bin forge-runner` | **PASS** — 0 errors, 0 warnings in new/modified files |
| `forge-host` front-door loopback HTTP tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --no-default-features --features host --lib runner::http` | **PASS** — 21 passed, 0 failed (includes `release_staging` loopback restart-request & multi-chunk `artifact.fetch` tests) |
| `forge-work` staging & delivery contracts | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib release_staging` & `event_delivery` | **PASS** — `release_staging`: 2 passed; `event_delivery`: 9 passed, 0 failed |
| `forge-scene` BDD (distribution + publisher + stager + JetStream provision) | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution --test bdd_forge_jetstream_provision` | **PASS** — `bdd_release_pvc_distribution`: 3 passed (including 4 new capability-voiced stager scenarios); `bdd_forge_jetstream_provision`: 2 passed, 0 failed |
| `forge-repo check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | **PASS** — `Core layer check: 0 error(s)` |
| `forge-repo check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | **PASS** — `Process-exec guard: 0 error(s) (2426 files scanned, 7 allowlisted sites across 6 files)` |
| Dependency, lock, workspace, import & hygiene guards | `check-deps`, `check-cargo-locks src/rust`, `check-workspaces src/rust`, `check-imports src/rust`, `git diff --check` | **PASS** — 31 packages, 392 lock identities, 0 import diagnostics on sub-slice B files, 0 whitespace errors, 0 `.sh` scripts under `src/resources/deploy/k8s/`, 0 `unsafe` blocks, all touched `.rs` files `< 1000` lines (max 948) |

---

## 3. What Remains an Operator Step (Not Run in This Offline Pod)

1. **Cluster PVC & PV provisioning (protected rollout):**
   - Apply `forge-owned-release-claims.yaml` via Helm (`charts/forge-runtime`) to create the 7 `forge-<role>-owned` PVCs (`portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`, `event-relay`, `branch-guardian`) on `forge-workspace-local`, plus the `forge-database-global-release-ro` PV, `database/forge-release-binaries-ro` PVC, and `forge-global-release-readonly-projection` `ValidatingAdmissionPolicy` + binding.
   - Ensure the Mission Control host directory backing `forge-database-global-release-ro` (`/var/lib/forge-release/global-release` or the operator-configured `databaseProjection.hostPath`) matches the backing directory of `forge-release-binaries` with read-only permissions for `forge-pg-proxy`.
2. **Scoped credentials & runner wiring:**
   - Provision distinct `service-stager.token` and `mac-node-artifact-fetch.token` credentials in `forge-runner`'s `CREDENTIALS_DIRECTORY` (and corresponding K8s Secrets for `release-stager` sidecars and `mac-mini` workloads), and set `FORGE_RELEASE_GLOBAL_ROOT` on `forge-runner` to the read-only global release mount path.
   - Build and distribute `forge-service-stager` via `charts/forge-runtime-build` (`role: service-stager` or `release-publisher`).
3. **JetStream & PostgreSQL protected qualification:**
   - Live PostgreSQL 16 + live NATS JetStream integration (provisioning `FORGE_ORCHESTRATOR` stream and expanding the sealed 5-role `FORGE_RELEASES` consumer inventory to include `event-relay` and `branch-guardian` once admitted by the protected policy) was not run in this offline pod; offline proofs exercised `MemoryKernelStore`, `OutboxRelay`, `ScriptedJetStreamDriver`, real Unix symlink rotation, and real loopback HTTP dispatch.
4. **Sub-slice C (`forge-release-orchestrator`, assigned to Grok):**
   - Consuming `FORGE_ORCHESTRATOR` (`forge.orchestrator.restart.<role>`), executing clean Deployment rollouts with narrow `apps/v1/deployments` RBAC, `/owned/previous` automatic rollback on readiness failure, and migrating `runtime.yaml` / `environments/mission-control/forge-*.yaml` workloads off legacy `hostPath` release paths onto `/owned/latest` remain intentionally scoped to sub-slice C.

---

## 4. Working Tree Hygiene

- All sub-slice B tracked edits and this results file are committed on `feature/agy`. Pre-existing untracked historical `*_RESULTS.md` files from earlier jobs on the shared PVC were preserved untouched.

Verdict: PASS
