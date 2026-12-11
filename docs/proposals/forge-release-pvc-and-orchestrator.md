# Release-optimized build, global PVC artifact publication (`bin` / `lib` / `abi` / `web`), service-owned PVC staging, and orchestrator-driven rollout

**Status: proposal, drafted 2026-12-10 at Leonardo's request against baseline
`ee58a1399edcca5fe5e2625ec973c2f9cab648a4`. Not implemented. This standalone
proposal is queued separately from
`forge-branch-guardian-and-defects.md` for pub/sub execution by the Forge agent
pool (`FORGE_TASKS`). No runtime binaries, PVCs, or database tables are
activated by this document.**

Related references:

- [K3s event-stream delivery contract](../architecture/event-stream-delivery-contract.md)
- [Post-merge verification](../architecture/forge-post-merge-verification.md)
- [Artifact distribution diagram](../diagrams/mission-control-sagas/05-artifact-distribution.mmd)
- [Single-front-door routing](../../.agents/skills/design-forge-front-door/SKILL.md)
- [Module stitch scaffold](../../.agents/skills/scaffold-forge-module/SKILL.md)

## 1. Outcome and problem statement

Once `refs/heads/rc` passes full out-of-memory external integration and
fast-forwards `refs/heads/release`, `release` has one concrete job: compile the
**release-optimized (`--release`) artifact bundle** (executables, shared
libraries and ABI contracts, and frontend web assets), tag the verified bundle
as `latest` on the **Global Release PVCs**, and emit `forge.releases.ready` on
JetStream `FORGE_RELEASES` so every microservice copies its slice onto its
**owned PVC** and requests a clean restart from the **Release Orchestrator**.

On baseline `ee58a139`, half of this path exists only as unconnected scaffolding:

1. `charts/forge-runtime/values.yaml:19-22` declares
   `distributionClaims.release: forge-release-binaries`, and
   `forge-jetstream-streams.yaml:20-25` declares `release_consumers`
   (`portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`) on `FORGE_RELEASES`.
2. `forge-k8s::runtime_release::distribution` (`GlobalReleasePublisher` and
   `RoleReleaseConsumer`) models staging and digest verification over `FsOps`,
   but only for five backend binaries—excluding shared libraries, ABI
   compatibility manifests, and web frontend bundles (`forge-portal-web`,
   `forge-ide-web`, `forge-playtest-web`, `forge-studio`).
3. Live workloads in `charts/forge-runtime/templates/runtime.yaml:239-277` and
   `environments/mission-control/forge-*.yaml` still mount hardcoded commit SHAs
   and node `hostPath` directories (`/opt/homelab-forge/releases/.../bin` and
   `/opt/homelab-forge/releases/.../assets`) rather than service-owned PVCs.
4. Microservice pods set `automountServiceAccountToken: false`
   (`runtime.yaml:139`) and have no event-driven protocol to request a clean
   Deployment restart after staging a new `latest` version onto their owned PVC.

This standalone queued slice package delivers:

- **Unified release-optimized builder (`forge-release-publisher`)** producing
  `bin/`, `lib/`, `abi/abi.json`, and `web/` artifacts tagged as `latest` on
  Global Release PVCs (`forge-release-binaries` and `forge-release-web`).
- **ABI and wire-contract compatibility descriptors (`abi.json`)** preventing
  partial or ABI-incompatible binary/library/WASM swaps.
- **Per-microservice owned PVCs (`forge-<service>-owned`)** with atomic
  `latest` and `previous` version pointers populated from the read-only Global
  PVCs on `FORGE_RELEASES` (`forge.releases.ready`) events.
- **Zero-RBAC restart signaling (`release.service.restart_request@1`)** over
  `POST /forge/v1/dispatch` into `forge-release-orchestrator`, which drains the
  old pod, boots the new pod off `/owned/latest`, verifies `readinessProbe`, and
  automatically reverts `/owned/latest` -> `/owned/previous` (emitting a
  `FORGE_DEFECTS` ticket) if startup fails.

## 2. Global Release PVC layout and ABI contract

The shared base container image (`localhost/forge-base:latest`,
`imagePullPolicy: Never`) remains strictly tool-only. All shipping code and
assets live in immutable version directories on the Global Release PVCs:

```text
/global-release/
  .staging/<version>/                 # Scratch write area; invisible to consumers
  releases/<version>/
    bin/                              # --release LTO binaries (forge-portal, forge-mcp, ...)
    lib/                              # Shared libraries (.so / plugin artifacts)
    abi/
      abi.json                        # ABI epoch, symbol digests, WASM/HTTP contract versions
    web/
      portal/                         # forge-portal-web + forge-ide-web WASM/JS/CSS + manifest.json
      studio/                         # forge-studio + forge-playtest-web bundles + manifest.json
    manifest.json                     # Complete path -> lowercase SHA-256 + role slice index
  latest -> releases/<version>        # Atomic symlink swap after full read-back SHA-256 pass
  latest.json                         # {version, promotion_seq, commit, abi_epoch, manifest_sha256}
```

### 2.1 `abi/abi.json` schema

```json
{
  "schema_version": 1,
  "version": "000148-ee58a139",
  "promotion_seq": 148,
  "commit": "ee58a1399edcca5fe5e2625ec973c2f9cab648a4",
  "rustc_version": "1.97.1",
  "target_triple": "x86_64-unknown-linux-gnu",
  "abi_epoch": 12,
  "min_compatible_abi_epoch": 12,
  "contracts": {
    "forge_envelope_version": 1,
    "forge_dispatch_contract_version": 1,
    "portal_wasm_protocol_version": 1,
    "portal_wasm_abi_sha256": "6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b"
  },
  "shared_libraries": {
    "libforge_plugin_abi.so": {
      "soname": "libforge_plugin_abi.so.12",
      "exported_symbols_sha256": "d4735e3a265e16eee03f59718b9b5d03019c07d8b6c51f90da3a666eec13ab35"
    }
  },
  "coupled_roles": [
    ["pg-proxy", "event-relay"],
    ["portal", "source-agent"]
  ]
}
```

`GlobalReleasePublisher` writes `.staging/<version>`, promotes it to
`releases/<version>`, reads back every file to verify SHA-256 parity against
`manifest.json`, atomically swaps `latest` and `latest.json`, and commits
`DeliveryKind::ReleaseReady` into `PgKernelStore` + `PgKernelOutbox` ->
JetStream `FORGE_RELEASES` (`forge.releases.ready`).

## 3. Service-owned PVC layout and cross-namespace / multi-node topology

Every stateful or stateless Forge microservice owns an isolated
`PersistentVolumeClaim` (`forge-<role>-owned`, `storageClassName: forge-workspace-local`):

```text
/owned/
  staged/<version>/                   # Verified copy from /global-release/releases/<version>
  versions/<version>/                 # Promoted immutable local slice (bin/, lib/, abi/, web/)
  previous -> versions/<prev_ver>     # Retained last-healthy slice for 1-second rollback
  latest   -> versions/<version>      # Active slice selected on pod boot
  active.json                         # {version, promotion_seq, abi_epoch, manifest_sha256}
```

### 3.1 Storage topology rules across namespaces and nodes

1. **Same-namespace Mission Control services (`cicd`)**: Mount
   `forge-release-binaries` and `forge-release-web` with `readOnly: true` at
   `/global-release`, and mount `forge-<role>-owned` read-write in the
   `release-stager` sidecar (read-only in the main `forge` workload container).
2. **Cross-namespace Mission Control services (`database/forge-pg-proxy`)**:
   Bind a read-only `PersistentVolume` projection in `database` backed by the
   same immutable global release directory on Mission Control, guarded by a
   `ValidatingAdmissionPolicy` prohibiting non-`readOnly` mounts outside the
   `cicd` Release Publisher Job.
3. **Cross-node Mac mini workloads (`mac-mini` `192.168.4.95`)**: Because local
   Mission Control PVs do not mount across LAN nodes, Mac-pinned services
   consume the same `FORGE_RELEASES` event and stream their role slice through
   `POST /forge/v1/dispatch` (`Forge-Destination: release.artifact.fetch@1`),
   verifying the exact `manifest.json` SHA-256 digests before flipping
   `/owned/latest` on Mac-local storage.

## 4. Zero-RBAC restart event and `forge-release-orchestrator` FSM

Microservice pods never receive Kubernetes API tokens
(`automountServiceAccountToken: false`) and never self-terminate via
`process::exit` on release arrival.

### 4.1 Front-door routes (`POST /forge/v1/dispatch`)

| `Forge-Destination` (`@1`) | Authorized principal | Request -> Effect |
| --- | --- | --- |
| `release.bundle.publish` | `forge_release_publisher` | `ReleaseBundlePublished` -> records `ReleaseManifest` artifact and enqueues `FORGE_RELEASES` (`forge.releases.ready`) |
| `release.artifact.fetch` | `forge_mac_node` | `ReleaseArtifactFetch` -> streams bounded role artifact chunk verified against `manifest_sha256` |
| `release.service.restart_request` | `forge_service_stager` | `ServiceRestartRequest` -> opens/updates `release_promotion` orchestration and enqueues `forge.orchestrator.restart.<role>` |
| `release.orchestrator.settle` | `forge_release_orchestrator` | `OrchestratorRestartSettle` -> records `Activated` or `RolledBackToPrevious` (+ `FORGE_DEFECTS` ticket on failure) |

### 4.2 Deterministic five-step rollout and rollback sequence

1. **Consume and copy**: On `forge.releases.ready`, each service's
   `release-stager` sidecar reads `/global-release/releases/<version>/manifest.json`
   and `abi/abi.json`, copies only its role's `bin/`, `lib/`, and `web/` files
   into `/owned/staged/<version>/`, verifies every SHA-256 digest and
   `abi_epoch` rule, moves to `/owned/versions/<version>/`, points
   `/owned/previous` to the current version, and atomically flips `/owned/latest`.
2. **Submit restart event**: The stager calls `POST /forge/v1/dispatch`
   (`Forge-Destination: release.service.restart_request@1`) with
   `{service_role, namespace, deployment, from_version, target_version, promotion_seq, abi_epoch, staged_manifest_sha256, coupled_roles}`
   (which `forge-work` wraps with `{schema_version, event_id, kind}` into a
   12-field `FORGE_ORCHESTRATOR` event on `forge.orchestrator.restart.<role>`)
   and acknowledges its `FORGE_RELEASES` message once PostgreSQL confirms the
   durable orchestration row.
3. **Dependency and ABI-epoch gating**: `forge-release-orchestrator` (the sole
   pod holding narrow `apps/v1/deployments` patch/watch RBAC) orders restarts
   deterministically (`pg-proxy` -> `event-relay` -> core workers -> `mcp` /
   `portal`) and releases `coupled_roles` together when `abi_epoch` increments.
4. **Shutdown old, boot new from `/owned/latest`**: The orchestrator triggers a
   clean Deployment cycle (`SIGTERM` drain). On startup, the pod's tamper-proof
   `stage-owned-release` `initContainer` (`runtime_release/activation.rs`)
   copies and SHA-256-verifies `/owned/latest/bin/$(FORGE_ROLE)` and
   `/owned/latest/lib/*` into read-only `emptyDir` `/opt/forge/runtime` and
   mounts `/owned/latest/web` read-only. Zero hardcoded commit SHAs remain in
   `environments/mission-control/*.yaml`.
5. **Readiness confirmation or 1-second `/owned/previous` rollback**:
   - **Green**: When `readinessProbe` (`role-readiness.yaml`) reports `1/1 Ready`,
     the orchestrator settles `Activated` and prunes versions older than
     `previous` on `/owned`.
   - **Red**: On startup crash or probe timeout, the orchestrator dispatches a
     recovery Job flipping `/owned/latest` back to `/owned/previous`, restarts
     the Deployment onto the proven healthy version, and emits a
     `FORGE_DEFECTS` event (`failed_tier = 'release'`) with the startup log
     artifact.

## 5. Sub-slices for pub/sub agent queue execution

Once queued into `FORGE_TASKS`, Muse (or the task coordinator) dispatches three
bounded sub-slices in order, each with non-author peer review:

| Sub-slice | Suggested author -> reviewer | Scope | Verification gate |
| --- | --- | --- | --- |
| `release-pvc-A-builder-and-abi` | `codex` -> `grok` | Extend `GlobalReleasePublisher` and `charts/forge-runtime-build` into `forge-release-publisher` producing `--release` `bin/`, `lib/`, `abi/abi.json`, and `web/` bundles on `forge-release-binaries` + `forge-release-web`, flipping `latest`, and emitting `release.bundle.publish@1` -> `FORGE_RELEASES` | Unit + `forge-scene` BDD (`bdd_release_pvc_distribution`) + SHA-256/ABI manifest tests green |
| `release-pvc-B-owned-pvc-stager` | `agy` -> `codex` | Provision `forge-<role>-owned` PVCs + `database` RO PV projection; implement `forge-service-stager` sidecar (`RoleReleaseConsumer` over `FORGE_RELEASES` + `release.artifact.fetch@1` for `mac-mini`) flipping `/owned/previous` and `/owned/latest` and calling `release.service.restart_request@1` | PG16 + real NATS `FORGE_RELEASES` staging & digest-corruption rejection tests green |
| `release-pvc-C-orchestrator-restart` | `grok` -> `agy` | Implement `forge-release-orchestrator` (`FORGE_ORCHESTRATOR` consumer + narrow Deployment restart RBAC + ABI/prerequisite ordering + readiness watch + automatic `/owned/previous` rollback -> `FORGE_DEFECTS`); migrate `runtime.yaml` and `environments/mission-control/forge-*.yaml` off `hostPath` release paths onto `/owned/latest` | Ephemeral K3s namespace rollout + induced bad-binary `/owned/previous` auto-rollback smoke green |
