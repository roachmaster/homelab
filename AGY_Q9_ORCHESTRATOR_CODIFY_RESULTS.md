# Q9 Codification Slice Results — `forge-release-orchestrator` + `forge-event-relay` Declarative Control

- **Base revision:** `be651c4693820917d989106912ec559d4c33ec58` (`origin/main`, PR #188 merged)
- **Branch:** `feature/agy`
- **Commit:** `33ba3f5b8` (`Q9: codify event-relay overlay, orchestrator overlay/chart, and JetStream orchestrator identity`)
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `helm v4.3.2+g8346aaa`
- **Build output cleanup:** Deleted `/tmp/target-agy-q9-orchestrator`, verified checkout `target/` and `src/rust/infrastructure/target` absent; preserved `CARGO_HOME` (`/workspace/coverage/cargo`).

## What Changed

1. **`src/resources/deploy/k8s/environments/mission-control/forge-event-relay.yaml`** (new)
   - Codified the operator's live `forge-event-relay` overlay with `ownedRelease.stager.dispatchOrigin` corrected to `http://192.168.4.162:18083`, `dispatchSecret: forge-service-stager-dispatch`, `natsSecret: forge-jetstream-release-event-relay`, `binarySubPath: latest/bin/forge-service-stager`, and `relay.owner: "mission-control"`.
2. **`src/resources/deploy/k8s/environments/mission-control/forge-release-orchestrator.yaml`** (modified)
   - Fixed `orchestrator.binarySubPath` from stale `current/bin/forge-release-orchestrator` to `latest/bin/forge-release-orchestrator`; preserved `image: localhost/forge-base:latest`, `distributionClaim: forge-release-binaries`, `natsUrl`, `natsSecret: forge-jetstream-orchestrator`, and `ownedHostRoot: /var/lib/forge-release/owned`.
3. **`src/resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf`** (modified)
   - Added minimal NATS/JetStream user `"orchestrator"` (`password: $FORGE_JS_ORCHESTRATOR_PASSWORD`):
     - `publish`:
       - `"$JS.API.STREAM.INFO.FORGE_ORCHESTRATOR"`
       - `"$JS.API.CONSUMER.INFO.FORGE_ORCHESTRATOR.forge-release-orchestrator"`
       - `"$JS.API.CONSUMER.MSG.NEXT.FORGE_ORCHESTRATOR.forge-release-orchestrator"`
       - `"$JS.ACK.FORGE_ORCHESTRATOR.forge-release-orchestrator.>"`
       - `"forge.defects.release.*"` (required by `JetDefects` in `forge-release-orchestrator.rs:180-201` / `orchestrator.rs:377-381` when filing rollback defects on `FORGE_DEFECTS`)
     - `subscribe`: `["_INBOX.orchestrator.>"]` (matching `JetStreamSession::connect(..., "_INBOX.orchestrator")` in `src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs:260-264`).
4. **`src/resources/deploy/k8s/charts/forge-jetstream/templates/_workspace.tpl`** (modified)
   - Added `"orchestrator"` to `forge-jetstream.roles` (line 34). This declaratively provisions `Secret/forge-jetstream-orchestrator` in namespace `cicd` (with `helm.sh/resource-policy: keep`, base64 `username: orchestrator`, and preserved/generated `password` via `templates/credentials.yaml:6-38`) and injects `FORGE_JS_ORCHESTRATOR_PASSWORD` into `StatefulSet/forge-jetstream` (via `templates/broker.yaml:78-84`) using the exact mechanism already used by `admin`, `publisher`, `worker`, `guardian`, `workspace-*`, and `release-*`.
5. **`src/resources/deploy/k8s/charts/forge-runtime/values.yaml`** & **`templates/release-orchestrator.yaml`** (modified)
   - Updated default `orchestrator.binarySubPath` from `current/bin/forge-release-orchestrator` to `latest/bin/forge-release-orchestrator` (`values.yaml:114`, `release-orchestrator.yaml:9`).
   - Tightened template validation (`release-orchestrator.yaml:10-12`) to reject `current/` prefixes and require `/bin/forge-release-orchestrator`, and changed `stage-orchestrator` (`release-orchestrator.yaml:98`) to install `/global-release/{{ $binary }}` rather than discarding the subpath prefix.
   - Added `forge.thedevex.com/jetstream-client: "true"` to the `forge-release-orchestrator` Pod template labels (`release-orchestrator.yaml:83`) so `NetworkPolicy/forge-jetstream-isolation` (`forge-jetstream/templates/broker.yaml:133-135`) permits TCP:4222 ingress from the orchestrator pod to `forge-jetstream`.
   - Verified RBAC in `release-orchestrator.yaml:26-61`: already renders `ServiceAccount/forge-release-orchestrator` (`automountServiceAccountToken: true`) and per-namespace `Role`/`RoleBinding` in `mission-control`, `cicd`, and `database` granting `apiGroups: ["apps"]`, `resources: ["deployments"]`, `verbs: ["get", "patch", "watch"]` — sufficient for `KubeDeploy::patch_deployment` and `get_deployment`.
6. **`src/rust/infrastructure/forge-k8s/tests/release_orchestrator_chart.rs`** & **`dispatch_origin_overlay_ratchet.rs`** (modified)
   - Added three non-ignored Helm-rendered contract tests in `release_orchestrator_chart.rs`:
     - `orchestrator_overlay_renders_latest_binary_subpath_jetstream_label_and_resolvable_nats_secret`
     - `jetstream_chart_renders_orchestrator_user_secret_and_minimal_grants`
     - `event_relay_overlay_renders_with_http_dispatch_origin_and_stager_wiring`
   - Extended `dispatch_origin_overlay_ratchet.rs` (`mission_control_overlays_only_use_sanctioned_dispatch_origins`) to require `forge-event-relay.yaml` alongside `forge-branch-guardian.yaml` and `forge-github-observer.yaml`.

## Consumer & Secret Provisioning Mechanisms Verified

- **`FORGE_ORCHESTRATOR` stream & `forge-release-orchestrator` consumer:** Created and reconciled unconditionally by `forge-k8s jetstream-configure` via `JetStreamSession::configure` in `src/rust/kernel/forge-clients/src/jetstream.rs:380-394` (`ORCHESTRATOR_STREAM = "FORGE_ORCHESTRATOR"`, `ORCHESTRATOR_CONSUMER = "forge-release-orchestrator"`, `ORCHESTRATOR_SUBJECT = "forge.orchestrator.restart.>"`). `forge-jetstream-streams.yaml` does not list orchestrator consumers individually because `configure()` always ensures `FORGE_ORCHESTRATOR` + `forge-release-orchestrator` alongside `FORGE_TASK_ADVISORIES` + `forge-relay`.
- **`forge-jetstream-*` Secrets:** All working identities (`admin`, `publisher`, `worker`, `guardian`, `workspace-*`, `release-*`) are declaratively provisioned by the `forge-jetstream` Helm chart (`templates/credentials.yaml:6-38` iterating `forge-jetstream.roles` from `templates/_workspace.tpl:33-42`). Adding `"orchestrator"` to `forge-jetstream.roles` declaratively provisions `Secret/forge-jetstream-orchestrator` in `cicd` in the exact same shape.

## Found Defects (Reported; Out of Scope to Invent Secrets or Alter Unscoped Templates)

1. **Missing declarative provisioning of `Secret/forge-service-stager-dispatch` (explains empty `FORGE_STAGER_DISPATCH_TOKEN` on guardian and relay):**
   - `src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml:512-516` wires `FORGE_STAGER_DISPATCH_TOKEN` via `valueFrom.secretKeyRef: { name: {{ $stager.dispatchSecret | quote }}, key: token }` for both `forge-branch-guardian.yaml:16` and `forge-event-relay.yaml:16` (`dispatchSecret: forge-service-stager-dispatch`).
   - `src/resources/deploy/k8s/charts/forge-runtime/templates/credentials.yaml:1-39` only creates operator Secrets for `pg-proxy`, `ci`, and `github-ingress`; no Helm chart creates `Secret/forge-service-stager-dispatch`.
   - On Mission Control, `src/resources/deploy/mission-control/agent-runner/setup-runner.sh:77` mints `/etc/homelab-forge/agent-runner/service-stager.token` (consumed by `forge-agent-runner-dispatch.service:23` and `forge-host/src/host/runner/http/release_staging.rs:309`), but `setup-runner.sh:85-96` only syncs `Secret/forge-github-observer-credentials` (and git-writer secrets) into K3s — it never creates/syncs `Secret/forge-service-stager-dispatch` (`token` key) in `cicd` (or `mission-control` / `database`). Consequently, the chart cannot inject a real bearer token for either `branch-guardian` or `event-relay` unless `setup-runner.sh` (or an operator sync) projects `service-stager.token` into `Secret/forge-service-stager-dispatch`.
2. **Missing runner-dispatch NetworkPolicy egress for `event-relay` stager sidecar:**
   - `src/resources/deploy/k8s/charts/forge-runtime/templates/network.yaml:24-61` allows `event-relay` egress only to `forge-jetstream:4222` and `kube-dns:53`. Unlike `branch-guardian` (`network.yaml:51-60`) and `github-observer` (`network.yaml:89-95`), `event-relay` has no egress rule to `192.168.4.162/32:18083` for its `release-stager` sidecar's `POST /forge/v1/dispatch` (`release.service.restart_request@1`) calls. Left untouched here to respect the slice's scope constraint on `forge-runtime`.
3. **Orchestrator Pod label gap (fixed in this slice):**
   - `src/resources/deploy/k8s/charts/forge-runtime/templates/release-orchestrator.yaml:80-82` previously omitted `forge.thedevex.com/jetstream-client: "true"`, which would have caused `NetworkPolicy/forge-jetstream-isolation` (`forge-jetstream/templates/broker.yaml:133-135`) to block the orchestrator's JetStream connection on TCP:4222. Fixed in `release-orchestrator.yaml:83`.

## Verification Record

### 1. Pre-fix failure proof (new tests executed against unmodified `be651c469`)
- `CARGO_TARGET_DIR=/tmp/target-agy-q9-orchestrator cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test dispatch_origin_overlay_ratchet` -> exit code `101` (`1 passed; 1 failed`: `mission_control_overlays_only_use_sanctioned_dispatch_origins` panicked on missing `forge-event-relay.yaml`).
- `CARGO_TARGET_DIR=/tmp/target-agy-q9-orchestrator cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test release_orchestrator_chart` -> exit code `101` (`2 passed; 3 failed`: all 3 new tests failed on missing `forge-event-relay.yaml`, stale `current/bin/forge-release-orchestrator`, and missing `user: "orchestrator"`).

### 2. Post-fix `helm template` and phantom-origin verification
- `helm template forge-event-relay src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-event-relay.yaml` -> exit code `0`.
- `helm template forge-release-orchestrator src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-release-orchestrator.yaml` -> exit code `0`.
- `helm template forge-jetstream src/resources/deploy/k8s/charts/forge-jetstream -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-jetstream.yaml` -> exit code `0`; rendered `ConfigMap/forge-jetstream` contains the `user: "orchestrator"` block with its `FORGE_ORCHESTRATOR` + `forge.defects.release.*` + `_INBOX.orchestrator.>` grants, `Secret/forge-jetstream-orchestrator` in `cicd`, and `FORGE_JS_ORCHESTRATOR_PASSWORD` on `StatefulSet/forge-jetstream`.
- `grep -rn "runner.mission-control.internal"` across both overlays and both rendered manifests -> 0 matches.

### 3. Post-fix `cargo test -p forge-k8s`
- Targeted contract tests:
  `CARGO_TARGET_DIR=/tmp/target-agy-q9-orchestrator cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test release_orchestrator_chart --test dispatch_origin_overlay_ratchet`
  -> exit code `0` (`dispatch_origin_overlay_ratchet`: `2 passed; 0 failed`; `release_orchestrator_chart`: `5 passed; 0 failed`).
- Full `forge-k8s` suite:
  `CARGO_TARGET_DIR=/tmp/target-agy-q9-orchestrator cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --no-fail-fast`
  -> exit code `101`: **43 targets run, 190 passed, 1 failed, 21 ignored**.
  - Sole failure (pre-existing on unmodified `be651c469`, per brief): `runner_release_credentials_contract::setup_runner_mints_disjoint_release_tokens_and_units_load_them` (`setup-runner.sh does not mint mac-node-artifact-fetch.token`).
  - All other 42 test targets (`190/190` tests, including `iac_alignment_contract`, `no_hardcoded_shas_contract`, `pod_hygiene_chart_contract`, `release_orchestrator_chart`, `dispatch_origin_overlay_ratchet`, `owned_pvc_stager_chart`, `release_subscriber_manifest`) passed.
- Helm-gated ignored chart tests:
  `CARGO_TARGET_DIR=/tmp/target-agy-q9-orchestrator cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test owned_pvc_stager_chart --test release_subscriber_manifest --test static_helm_contract --test workspace_supervisor_chart -- --ignored workspace_subscriber_credentials_are_scoped_to_the_declared_durable_consumers rendered_role_credentials_and_namespaces_match_both_sides_of_the_broker_route helm_renders_seven_owned_pvcs_database_ro_projection_and_stager_sidecars github_observer_renders_tracked_deployment_paired_credentials_and_egress_policy`
  -> exit code `0` (`4 passed; 0 failed`).

Verdict: PASS
