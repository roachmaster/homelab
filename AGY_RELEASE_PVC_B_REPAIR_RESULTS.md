# Release PVC Sub-Slice B Repair (Q2) + Release PVC C Peer Review — Results

- **Roadmap node:** `Q2` (Wave 1, Lane B) — Repair of Codex `CHANGES_REQUIRED` findings on PR #164 (`release-pvc-B-owned-pvc-stager`) + peer review of PR #170 (`release-pvc-C-orchestrator-restart`, Grok)
- **Author / Reviewer:** `agy` (`feature/agy`)
- **Base:** `origin/main` at `f74d879f9adc016c4ccab9ae1b78c359ec14c925` (`f74d879f9`)
- **Final implementation HEAD:** `5556dcc4d` on `feature/agy` (3 clean substantive commits: `8b351dc84`, `e02d29113`, `5556dcc4d`; zero WIP or results-only commits)
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-agy-q2-pvcb-repair-01-m4zgk`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Pre-existing results file:** None existed at start (no prior Verdict line to delete).
- **Boundaries check:**
  - `git diff --name-only origin/main..5556dcc4d -- src/resources/deploy/mission-control/sql/` is empty (zero migration edits).
  - Every rendered owned-PVC workload preserves `automountServiceAccountToken: false` and `localhost/forge-base:latest`, with zero hardcoded 40-hex commit SHAs.
  - Publisher read-back verification (`distribution/pvc.rs`) and global-release read-only `ValidatingAdmissionPolicy` (`owned-release-claims.yaml`) are preserved intact.
- **Publication & cluster state:** Three clean substantive commits landed locally on `feature/agy` (`8b351dc84`, `e02d29113`, `5556dcc4d`); not pushed and not applied to live K3s or PostgreSQL.

---

## 1. Finding-by-Finding Repair Summary (Release PVC Sub-Slice B)

### Finding 1 (High) — Rotation atomicity — **FIXED** (`8b351dc84`)
- **Change:** Replaced the `previous`-first two-rename sequence in `src/rust/infrastructure/forge-k8s/src/runtime_release/distribution/stager.rs` with a crash-safe `RotationIntent` journal (`.rotation.intent`, written atomically via temp file + `sync_all` + rename + `sync_dir`) and **`latest`-first** selector rotation (`rotate_selectors_with_hook`):
  1. Write & fsync `.rotation.intent { from_version, target_version }`.
  2. Rename 1: atomically swap `/owned/latest -> versions/<target_version>` + `sync_dir`. At this midpoint, `/owned/previous` still points to the prior rollback version (or is absent on the first upgrade), so `previous == latest` can **never** exist on disk.
  3. Rename 2: atomically swap `/owned/previous -> versions/<from_version>` + `sync_dir`.
  4. Remove `.rotation.intent` + `sync_dir`.
- Added `recover_rotation` / `OwnedPvcStager::recover_pending_rotation`, invoked both under `.stager.lock` at the start of `stage_release` and at process startup in `src/rust/infrastructure/forge-k8s/src/bin/forge-service-stager.rs`: if interrupted after Rename 1, it completes Rename 2 (`previous -> versions/<from_version>`) and removes `.rotation.intent` before any restart request or subsequent release runs; if interrupted before Rename 1, it cleans `.rotation.intent` without touching selectors.
- **Proof:** Added `interruption_between_selector_renames_preserves_rollback_invariant_and_recovers` and `startup_recovery_restores_previous_after_first_rotation_interruption_and_cleans_unstarted_intent` in `stager_tests.rs`, injecting a crash right between Rename 1 and Rename 2 and asserting `previous != latest`, intact rollback target `v1`, zero restart emission during crash, and exact recovery (`previous -> v2`, `latest -> v3`, one restart request with `from_version = Some(v2)`).

### Finding 2 (High) — Restart emission durability & broker ACLs — **FIXED** (`8b351dc84`, `5556dcc4d`)
- **Stager durability (`8b351dc84`):** Updated `emit_restart_once` in `stager.rs` to call `ensure_active_metadata_link(owned_root)` and `sync_dir(owned_root)` unconditionally **before** invoking `emitter.execute(request)`, ensuring directory durability precedes restart acceptance on both the normal path and the `AlreadyActive` replay path. Verified in `startup_recovery_restores_previous_after_first_rotation_interruption_and_cleans_unstarted_intent` (replays after unlinking `active.json`, proving restoration + sync before emit).
- **Broker stream & ACLs (`5556dcc4d`):**
  - *Resolved by sub-slice C (PR #170):* `src/rust/kernel/forge-clients/src/jetstream.rs:371-385` already declares the `FORGE_ORCHESTRATOR` stream (`forge.orchestrator.restart.>`) and durable consumer `forge-release-orchestrator`.
  - *Still missing on current main and fixed here:* Added `"forge.orchestrator.restart.>"` and `"$JS.API.STREAM.INFO.FORGE_ORCHESTRATOR"` to the `publisher` principal's `publish` permissions in `src/resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf` and `src/resources/deploy/k8s/charts/forge-rc-smoke/templates/broker-config.yaml`, guarded by `owned_pvc_stager_chart.rs`.

### Finding 3 (Medium) — Contract fidelity (`promotion_seq` and `coupled_roles`) — **FIXED** (`8b351dc84`, `e02d29113`)
- **Audit of C (`PR #170`) on current main:** `src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator.rs:505-510` derives `promotion_seq` from the canonical version string (`seq(&request.target_version)`), **but** `orchestrator.rs:34-37` hardcodes `const COUPLED_ON_EPOCH: [[&str; 2]; 2] = [["pg-proxy", "event-relay"], ["portal", "source-agent"]]` and never reads `abi/abi.json` from `/owned`. Therefore coupling is **not** derived from the staged ABI descriptor, so closing as `BY-DESIGN` would be false.
- **Change:** Added explicit `promotion_seq: u64` and `coupled_roles: Vec<Vec<String>>` to:
  - `ServiceRestartRequest` in `stager.rs` (populated from `announcement.promotion_seq` and `abi.coupled_roles`; on the `AlreadyActive` replay path, loaded from `/owned/versions/<version>/abi/abi.json` and validated against the announcement).
  - `ServiceRestartRequestInput` in `src/rust/runtime/forge-work/src/release_staging.rs` (including metadata and orchestration overview).
  - `ServiceRestartRequestEvent` in `src/rust/runtime/forge-work/src/event_delivery.rs` (12-field wire schema; validates `promotion_seq > 0`, `target_version` numeric prefix matches `promotion_seq`, and each `coupled_roles` group has `>= 2` distinct valid DNS-label role names).
  - Updated `docs/proposals/forge-release-pvc-and-orchestrator.md` §4.2 step 2 to document the 12-field wire contract.
  - Note: Sub-slice C's `orchestrator.rs:407-410` still enforces `fields.len() == 10` on current main; that incompatibility is recorded as Blocker #1 in `## Release PVC C review` below.

### Finding 4 (High) — Chart and RBAC hygiene — **FIXED** (`5556dcc4d`, `e02d29113`)
- **4a — Digest verification before stager install (`5556dcc4d`):**
  - Changed `ownedRelease.stager.binarySubPath` default in `charts/forge-runtime/values.yaml` from `current/bin/forge-service-stager` to `latest/bin/forge-service-stager`, added optional `ownedRelease.stager.binarySha256` and `distributionClaim`, and rejected mutable `current/` paths in `templates/runtime.yaml`.
  - Updated `stager-distribution` volume in `runtime.yaml` to mount the read-only global release claim (`forge-release-binaries` or `forge-release-binaries-ro` for `pg-proxy`, preserving the read-only `ValidatingAdmissionPolicy`).
  - Replaced the unverified `/usr/bin/install` in the `stage-service-stager` initContainer with a deterministic `/usr/bin/node -e` verifier that resolves `FORGE_STAGER_SOURCE_PATH` once via `realpathSync` (preventing TOCTOU), checks `manifest.json` against `latest.json` (`manifest_sha256`), extracts `artifacts['bin/forge-service-stager']` (and checks optional `FORGE_STAGER_EXPECTED_SHA256`), copies to `.forge-service-stager.tmp` (`0555`), **read-back verifies** the staged file's SHA-256, and atomically renames to `/run/forge-stager/forge-service-stager` only on match (unlinking temp and exiting non-zero on mismatch).
  - **Proof:** `owned_pvc_stager_chart.rs` executes the literal rendered `stage-service-stager` script against both a valid bundle (asserting exit 0, exact bytes, mode `0555`) and a tampered binary (asserting non-zero exit and absent destination).
- **4b — `branch-guardian` role render support (`5556dcc4d`):**
  - Added `branch-guardian` (`cicd`, binary `forge-branch-guardian`, UID/GID `10085`) to `charts/forge-runtime/templates/_helpers.tpl`, `templates/runtime.yaml`, `templates/network.yaml` (default-deny + JetStream/DNS egress), and `files/role-readiness.yaml` (`/usr/bin/test -f /run/forge-guardian-state/ready`).
  - **Proof:** Real Helm renders for all seven owned-PVC roles (`portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`, `event-relay`, `branch-guardian`) succeed in both `owned_pvc_stager_chart.rs` and direct `helm template` invocations.
- **4c — Reconcile broker consumer inventory with seven owned claims (`5556dcc4d`):**
  - **Decision:** Declared the two missing release consumers (`event-relay` and `branch-guardian`) rather than shrinking the claims list, because all seven services have declared owned PVCs (`owned-release-claims.yaml`), orchestrator entries (`orchestrator.rs:24-47`), and stager roles (`stager.rs:25-33`).
  - Added `event-relay` and `branch-guardian` to `src/resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml` (`release_consumers`, 7 entries).
  - Added `src/resources/deploy/k8s/charts/forge-jetstream/files/owned-release-consumers.json` and wired `forge-jetstream.all-release-roles` into `templates/{_workspace.tpl,credentials.yaml,broker.yaml,release-client-egress.yaml}` so `forge-jetstream` renders NATS users, Secrets, and NetworkPolicies for all 7 release consumers **while preserving `files/release-roles.json` untouched** so `forge-ci-common`'s sealed 5-role protected-main policy hash (`native_policy_sha256`) remains unbroken (verified by `forge-ci-common`, 23 passed).
  - Updated `bdd_forge_jetstream_provision.rs` and `release_subscriber_manifest.rs` to assert all 7 consumers.
- **4d — Portal web slice symlink dependency (`e02d29113`):**
  - **Decision:** **Removed the absolute-symlink dependency** in `GlobalReleaseDirReader` **and** provisioned `FORGE_RELEASE_WEB_ROOT` in the runner's checked-in systemd configuration.
  - Extended `GlobalReleaseDirReader` (`forge-host/src/host/runner/http/release_staging.rs`) with `web_root: Option<PathBuf>` (wired from `FORGE_RELEASE_WEB_ROOT` in `bin/forge-runner.rs`): any `web/*` lookup resolves directly to `<web_root>/releases/<version>/<relative_path>`, bypassing the publisher's pod-internal absolute symlink in `<global_root>/releases/<version>/web`.
  - Provisioned `Environment=FORGE_RELEASE_GLOBAL_ROOT=/var/lib/forge-release/global-release` and `Environment=FORGE_RELEASE_WEB_ROOT=/var/lib/forge-release/global-release-web` in `src/resources/deploy/mission-control/agent-runner/forge-agent-runner.service` and `forge-agent-runner-dispatch.service`.
  - **Proof:** `front_door_enforces_restart_request_and_role_bound_bounded_artifact_fetch` creates a dangling absolute symlink at `<global_root>/releases/<ver>/web -> /nonexistent-publisher-web-mount/...` and proves `web/portal/app.wasm` still streams `200 OK` with verified bytes via `web_root`.

### Finding 5 (High) — Artifact fetch bounds and authorization — **FIXED** (`e02d29113`)
- **5a — Bounded server memory & I/O per chunk:**
  - Replaced whole-file `ReleaseFileLookup -> Vec<u8>` with bounded `ReleaseFileLookup { version, relative_path, expected_sha256, offset, max_bytes } -> ReleaseFileSlice { bytes, total_bytes }` in `forge-work/src/release_staging.rs`, capping `manifest.json` at `MAX_MANIFEST_BYTES` (1 MiB) and adding streaming `stream_sha256_hex` (64 KiB fixed buffer).
  - Updated `GlobalReleaseDirReader` (`forge-host/src/host/runner/http/release_staging.rs`) to stream-hash the open fd once in 64 KiB chunks on cache miss, cache verified file identity `(dev, ino, len, mtime_sec, mtime_nsec, expected_sha256)` in a bounded 256-entry map, and serve every chunk via `seek` + `take(max_bytes)` (`<= 512 KiB` peak chunk allocation, zero whole-file rehash per chunk; any on-disk replacement or tamper changes `fstat` identity and triggers a fresh streaming hash + `409 integrity_mismatch`).
  - **Proof:** `front_door_enforces_restart_request_and_role_bound_bounded_artifact_fetch` streams a 2 MiB binary across 32 × 64 KiB chunks and asserts `dir_reader.hash_passes() == 1` (not 32), exact byte reassembly, and `409 integrity_mismatch` after on-disk tampering.
- **5b — Role-bound fetch credentials:**
  - Replaced the single unbound `mac-node-artifact-fetch.token` with per-role credentials `CREDENTIALS_DIRECTORY/mac-node-artifact-fetch.<role>.token` loaded by `load_artifact_fetch_role_tokens` (pairwise distinct, disjoint from all other runner tokens, and failing closed if legacy unbound `mac-node-artifact-fetch.token` exists).
  - `dispatch_artifact_fetch` authenticates the bearer token in constant time to its bound `authenticated_role` and rejects `fetch_req.role != authenticated_role` with `403 denied` before touching the filesystem reader. Defense-in-depth: `serve_artifact_fetch_chunk(reader, authenticated_role, request)` enforces the same check in `forge-work` (`ArtifactFetchError::Forbidden`).
  - **Proof:** Verified in both `forge-work` unit tests (`ArtifactFetchError::Forbidden`, 0 reader calls) and `forge-host` loopback HTTP tests (`portal` token requesting `pg-proxy` returns `403`, `hash_passes() == 0`; unbound token file and cross-role token collisions rejected).

### Review Finding 1 wording correction (Sound) — **FIXED** (`8b351dc84`, `e02d29113`)
- Updated comments, test names, and BDD wording in `stager.rs:483`, `stager_tests.rs:2,326`, `release_pvc_stager.feature:8-11`, and `release_pvc_stager/stager.rs:681,736` to avoid claiming "zero `/owned` mutation" on a fresh claim where `.stager.lock` is created prior to verification, stating accurately that owned release versions, files, and selectors are not mutated.

---

## Release PVC C review

**Target reviewed:** PR #170 (`bc765e76c`, `release-pvc-C-orchestrator-restart`, Grok) as merged on current `origin/main` (`f74d879f9`).
**Verdict:** **CHANGES_REQUIRED** (2 Blocker, 4 High, 2 Medium, 1 Low)

### Blocker Findings

1. **[Blocker] Restart wire contract mismatch after Q2 repair + hardcoded `coupled_roles`**
   - **Evidence:** `src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator.rs:34-37`, `orchestrator.rs:401-444`, `src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs:297-300`.
   - **Defect:** `parse_restart_payload` enforces `fields.len() == 10` (`orchestrator.rs:407-410`) and rejects any `release.service.restart_request@1` event carrying `promotion_seq` and `coupled_roles` (the repaired 12-field contract emitted by `forge-service-stager` / `forge-work`). On the first delivered message, `bin/forge-release-orchestrator.rs:298` propagates the error and terminates the orchestrator process. Independently, `orchestrator.rs:34-37` hardcodes `const COUPLED_ON_EPOCH: [[&str; 2]; 2] = [["pg-proxy", "event-relay"], ["portal", "source-agent"]]` instead of reading `coupled_roles` from the event or staged `abi/abi.json`, so ABI-declared coupling changes or groups of size > 2 are ignored.
   - **Required fix:** Parse the 12-field `release.service.restart_request@1` contract (`promotion_seq` + `coupled_roles`), validate `promotion_seq` against `target_version`, and compute coupled restart batches dynamically from the event's `coupled_roles` (cross-checked against `RESTART_ORDER`).

2. **[Blocker] Missing JetStream NATS principal, Secret, ACLs, inbox alignment, and NetworkPolicy for `forge-release-orchestrator`**
   - **Evidence:** `src/resources/deploy/k8s/environments/mission-control/forge-release-orchestrator.yaml:5`, `src/resources/deploy/k8s/charts/forge-runtime/templates/release-orchestrator.yaml:80-83,137-143`, `src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs:256`, `src/resources/deploy/k8s/charts/forge-jetstream/templates/{_workspace.tpl,broker.yaml,credentials.yaml}`, `src/resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf`.
   - **Defect:** `forge-release-orchestrator.yaml` references `natsSecret: forge-jetstream-orchestrator`, but `charts/forge-jetstream` never creates a `forge-jetstream-orchestrator` Secret or an `orchestrator` NATS user with permissions to pull `FORGE_ORCHESTRATOR` (`forge-release-orchestrator`) and publish `FORGE_DEFECTS` (`forge.defects.release.>`). In addition, `release-orchestrator.yaml:80-83` omits the pod label `forge.thedevex.com/jetstream-client: "true"`, so `forge-jetstream-isolation` (`broker.yaml:132-135`) blocks TCP/4222 from the orchestrator pod. Finally, `bin/forge-release-orchestrator.rs:256` uses inbox prefix `"_INBOX.orchestrator"` rather than the broker's `_INBOX.FORGE.<ROLE>.>` convention.
   - **Required fix:** Provision the `orchestrator` NATS user, `forge-jetstream-orchestrator` Secret, scoped `FORGE_ORCHESTRATOR` pull + `FORGE_DEFECTS` publish ACLs, matching `_INBOX.FORGE.ORCHESTRATOR.>` prefix, and `forge.thedevex.com/jetstream-client: "true"` label (plus an explicit `NetworkPolicy` for the orchestrator pod).

### High Findings

3. **[High] Non-atomic `/owned/latest` rollback, missing fsync, and unhandled initial-release (`previous` absent) rollback**
   - **Evidence:** `src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator.rs:563-593`, `orchestrator.rs:319-347`.
   - **Defect:** `FsOwnedPointer::execute(RevertLatestToPrevious)` unlinks `/owned/latest` (`FsRequest::RemoveFile`, line 581) and then creates a new symlink (`FsRequest::SymlinkDir`, line 585) with no atomic temp-symlink rename and no directory `fsync`. A concurrent pod boot or crash in that window observes a missing `/owned/latest`. Moreover, when a service's very first release fails (`from_version: None`, no `/owned/previous` symlink), `read_link(&self.fs, &root.join("previous"))?` (`orchestrator.rs:565`) errors out of `rollback()` before `file_defect()` executes, so no defect is filed and the orchestrator crashes instead of settling `RolledBack { previous_version: None }` with `reverted: false`. Also, `orchestrator.rs:339` (`let _ = self.watch(request)?;`) discards whether the reverted previous version actually became ready.
   - **Required fix:** Use atomic symlink swap (`.latest.rollback` + rename + `fsync`), treat missing `previous` as `previous_version: None` / `reverted: false` so `FORGE_DEFECTS` is still filed, and surface rollback-readiness failure in the defect payload.

4. **[High] Owned-PVC boot fails when `/owned/latest/lib` is absent and skips SHA-256 verification on boot and orchestrator install**
   - **Evidence:** `src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml:177-204`, `src/resources/deploy/k8s/charts/forge-runtime/templates/release-orchestrator.yaml:94-104`.
   - **Defect:** `stage-owned-libraries` (`runtime.yaml:192-203`) runs `/usr/bin/cp -a --no-preserve=ownership -- /owned/latest/lib /opt/forge/runtime/lib`, which exits non-zero whenever a role slice contains no shared libraries (true for every current role in `forge-runtime-build/values.yaml`), causing `Init:CrashLoopBackOff`. In addition, `stage-owned-release` (`runtime.yaml:178-191`) copies `/owned/latest/bin/<roleBinary>` with zero SHA-256 verification against `/owned/latest/manifest.json` (while `$artifact.sha256` is omitted on owned overlays), and `stage-orchestrator` (`release-orchestrator.yaml:94-104`) installs `/global-release/latest/bin/forge-release-orchestrator` with zero manifest digest verification.
   - **Required fix:** Make library staging conditional on `/owned/latest/lib` existing, and SHA-256-verify staged binaries/libraries against `/owned/latest/manifest.json` (and `/global-release/latest/manifest.json` for `stage-orchestrator`) before handing off to the runtime container.

5. **[High] `RELEASE_RESTART_BOUND` (1s) conflicts with 5s `readinessProbe` + `Recreate` rollout, and `deployment_ready` can false-pass on the old pod**
   - **Evidence:** `src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator.rs:18`, `src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs:116-151`, `src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml:132,360`.
   - **Defect:** `bin/forge-release-orchestrator.rs:121-138` polls Deployment status for only 1 second (`RELEASE_RESTART_BOUND = Duration::from_secs(1)`), whereas workloads use `strategy.type: Recreate` (`runtime.yaml:132`), multiple initContainers, and `readinessProbe.periodSeconds: 5` (`runtime.yaml:360`). Worse, `deployment_ready` (`bin/forge-release-orchestrator.rs:144-151`) checks only `replicas > 0 && ready == replicas && unavailable == 0 && observed >= generation` without checking `updatedReplicas == replicas`, `availableReplicas == replicas`, or verifying `observedGeneration` advanced past the pre-patch generation — so an immediate poll after `PATCH` can falsely see the **old** pod as ready, while any poll once drain starts will inevitably time out at 1 second and trigger a false rollback. (Proposal §4.2 step 5's 1-second target is the rollback pointer revert budget once startup fails, not a 1-second pod startup timeout.)
   - **Required fix:** Separate startup readiness timeout from the 1-second rollback revert budget; capture pre-patch generation/revision and require `observedGeneration >= target_generation && updatedReplicas == replicas && readyReplicas == replicas && availableReplicas == replicas && unavailableReplicas == 0`.

6. **[High] `release-orchestrator.yaml` `hostPath` owned-root mounts do not align with dynamic `forge-workspace-local` PVCs or per-role UIDs**
   - **Evidence:** `src/resources/deploy/k8s/charts/forge-runtime/templates/release-orchestrator.yaml:87-91,144-149`, `src/resources/deploy/k8s/charts/forge-runtime/templates/owned-release-claims.yaml:24`, `src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml:42-43`.
   - **Defect:** `owned-release-claims.yaml:24` dynamically provisions `forge-<role>-owned` PVCs on `storageClassName: forge-workspace-local` (each bound to a provisioner-generated PVC directory), whereas `release-orchestrator.yaml:144-149` mounts static `hostPath` directories `/var/lib/forge-release/owned/<role>`. Even if manually aligned on disk, the orchestrator runs as `runAsUser: 10082`, while service pods run as distinct UIDs (`996`, `988`, `999`, `10080`, `10081`, `10085`), so the orchestrator pod cannot rewrite symlinks or prune version directories owned by those UIDs.
   - **Required fix:** Either execute rollback/prune via per-namespace recovery Jobs (Proposal §4.2 step 5) mounting the target `forge-<role>-owned` PVC under that role's UID/GID, or explicitly align static local PVs + shared group write permissions across all seven roles.

### Medium Findings

7. **[Medium] In-memory-only `activated` state disables ABI-epoch coupling after restart; poison message crashes process; dropped `Delivery` handles delay coupled-partner ACKs; missing `release.orchestrator.settle@1`**
   - **Evidence:** `src/rust/infrastructure/forge-k8s/src/runtime_release/orchestrator.rs:126-127,217-221`, `src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs:295-315`.
   - **Defect:**
     - `ReleaseOrchestrator.activated` is never hydrated from `/owned/<role>/active.json` at startup, so after any orchestrator restart `epoch_increments()` (`orchestrator.rs:217-221`) returns `false` on the first wave and silently bypasses ABI-coupled gating.
     - Any malformed payload causes `bin/forge-release-orchestrator.rs:298` to exit the process instead of NAK/dead-lettering.
     - When a request stays `pending` waiting for a coupled partner, `bin/forge-release-orchestrator.rs:306-308` skips ACK and drops the `Delivery` handle; if the partner arrives in the next batch, the first message cannot be ACKed until NATS redelivers it after `ack_wait`.
     - The orchestrator never calls `release.orchestrator.settle@1` (Proposal §4.1) to settle the `release_promotion` orchestration row opened by `forge-service-stager`.

8. **[Medium] Orchestrator binary does not verify NATS subject suffix matches `payload.service_role`**
   - **Evidence:** `src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs:280-285,295-300`.
   - **Defect:** Checks only `delivery.subject().starts_with("forge.orchestrator.restart.")` without verifying `delivery.subject() == format!("forge.orchestrator.restart.{}", request.service_role)`.

### Low Findings

9. **[Low] `JetStreamSession::check_streams` omits `ORCHESTRATOR_STREAM`, and `forge-ci.yaml` / `event-relay` lack owned overlays**
   - **Evidence:** `src/rust/kernel/forge-clients/src/jetstream.rs:273-278`, `src/resources/deploy/k8s/environments/mission-control/forge-ci.yaml:4`.
   - **Defect:** `check_streams()` checks only `[TASK_STREAM, RELEASE_STREAM]`, omitting `ORCHESTRATOR_STREAM`; `forge-ci.yaml` still carries `release: null` rather than `release.owned: true`, and `event-relay` has no Mission Control overlay yet.

---

## 2. Verification Gates Run (Final Code State `5556dcc4d`)

All Rust builds used `CARGO_TARGET_DIR=/workspace/tmp/target-q2-pvcb-repair` (outside source), `CARGO_HOME=/workspace/coverage/cargo`, and `--offline --locked`.

| Gate | Command | Result |
| --- | --- | --- |
| `forge-work --lib` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib -- --test-threads=8` | **PASS** — `224 passed; 0 failed; 0 ignored` |
| `forge-k8s` stager unit tests (incl. interruption & recovery) | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib runtime_release::distribution::stager -- --test-threads=8` | **PASS** — `7 passed; 0 failed; 0 ignored` |
| `forge-k8s` default test suite | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s -- --test-threads=8` | **PASS** — `172 passed; 0 failed; 24 ignored` (opt-in Helm/live tests) |
| `forge-k8s` real-Helm `owned_pvc_stager_chart` (all 7 roles + `branch-guardian` + live digest verifier) | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test owned_pvc_stager_chart -- --ignored --test-threads=1` | **PASS** — `1 passed; 0 failed` |
| `forge-k8s` real-Helm `release_subscriber_manifest` (7 release subscribers) | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test release_subscriber_manifest -- --ignored --test-threads=1` | **PASS** — `1 passed; 0 failed` |
| `forge-k8s` real-Helm `rc_smoke_chart_contract` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test rc_smoke_chart_contract -- --ignored --test-threads=1` | **PASS** — `1 passed; 0 failed` |
| `forge-k8s` `forge-service-stager` bin compile check | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --bin forge-service-stager -- --test-threads=1` | **PASS** — compiled cleanly (`0 tests, 0 failed`) |
| `forge-host --lib` + `forge-runner` bin | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --lib -- --test-threads=8` & `--bin forge-runner` | **PASS** — `94 passed; 0 failed; 0 ignored`; `forge-runner` compiled cleanly |
| BDD `bdd_release_pvc_distribution` | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_release_pvc_distribution -- --test-threads=8` | **PASS** — `4 passed; 0 failed` |
| BDD `bdd_forge_jetstream_provision` (7 consumers) | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_forge_jetstream_provision -- --test-threads=8` | **PASS** — `2 passed; 0 failed` |
| `forge-ci-common` (frozen 5-role policy check) | `cargo test --manifest-path src/rust/ci/Cargo.toml --offline --locked -p forge-ci-common -- --test-threads=8` | **PASS** — `23 passed; 0 failed` |
| Real Helm renders for all 7 owned-PVC roles + invariant checks | `helm template` for `portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`, `event-relay`, `branch-guardian` (asserting `automountServiceAccountToken: false`, `localhost/forge-base:latest`, `stage-service-stager`, `release-stager`, zero hardcoded 40-hex SHAs) | **PASS** — all 7 roles rendered exit 0 and passed all invariant checks |
| `forge-repo check-core-layers` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers src/rust` | **PASS** — `Core layer check: 0 error(s)` |
| `forge-repo check-process-exec` | `cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec src/rust` | **PASS** — `Process-exec guard: 0 error(s) (2422 files scanned, 7 allowlisted sites across 6 files)` |
| Whitespace / migrations boundary | `git diff --check` & `git diff --name-only origin/main..5556dcc4d -- src/resources/deploy/mission-control/sql/` | **PASS** — clean diff, zero migration files touched |

**Not-run / pre-existing disclosures:**
- No live K3s cluster apply, no live NATS server, and no live PostgreSQL 16 runs were executed from this offline job pod.
- When running optional `forge-k8s --test static_helm_contract -- --ignored`, `workspace_subscriber_credentials_are_scoped_to_the_declared_durable_consumers`, `tier3_live_helm_cli_contract_check`, `codex_workspace_coverage_mounts_only_its_selected_checkout`, and `coverage_job_checks_and_launches_the_same_private_copy` passed (4/6), while two unrelated pre-existing tests (`agent_proxy_stages_and_executes_its_own_immutable_bundle` and `ci_runtime_smoke_isolates_the_pinned_binary_and_fixture_token`) failed on pre-existing `origin/main` agent-proxy/ci-smoke assertions outside Q2 scope.

---

Verdict: PASS
