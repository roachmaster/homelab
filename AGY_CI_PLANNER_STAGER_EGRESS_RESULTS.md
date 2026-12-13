# CI Planner Release-Stager JetStream Egress Results (Q10 Defect, Ad-Hoc Register Row 21)

- **Slice:** `Q10` defect (`forge-ci-planner` `release-stager` JetStream egress — ad-hoc register row 21)
- **Base revision (`origin/main`):** `4ac12e28c0340633bb5bf6577994e44f2aa8a872` (`Merge pull request #211 from roachmaster/feature/muse`)
- **Branch:** `feature/agy`
- **Commit (`HEAD`):** `1f83eb0c4499f5edf2256cb95ac76a7bd03dffce` (`Q10: permit JetStream TCP 4222 and DNS egress for CI planner release-stager`) — single substantive commit above `origin/main`
- **Contract test file:** `src/rust/infrastructure/forge-k8s/tests/ci_planner_stager_egress_contract.rs` (`418` lines)
- **Pod / Hostname:** `forge-agy-ci-planner-stager-egress-01-9vz7c`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Publication / deployment state:** Committed locally on `feature/agy`; not pushed, not merged, not applied to live K3s.
- **Results file path note:** The assignment did not name a literal results filename; following the repository AGY convention (`AGY_GUARDIAN_CI_ENV_RESULTS.md`, `AGY_Q15_SQL_RESULTS.md`, `AGY_Q27_RESULTS.md`, job `forge-agy-ci-planner-stager-egress-01`), this record is written once to `AGY_CI_PLANNER_STAGER_EGRESS_RESULTS.md` (untracked so `git diff --name-only origin/main..HEAD` stays strictly inside the fence).
- **Build output cleanup:** Deleted `/tmp/target-agy-ci-planner-stager-egress`, `/workspace/homelab/src/rust/target` (created during `make check-deps`), and temporary `/tmp/overlays-*` / `/tmp/{before,after}-*.yaml` render files; verified zero `target/` directories remain under `/workspace/homelab` and `/tmp/target-agy-ci-planner-stager-egress` is absent; preserved shared `CARGO_HOME` (`/workspace/coverage/cargo`).

---

## Files Changed (`git diff --name-only origin/main..HEAD` — Strictly Inside Fence)

1. `src/resources/deploy/k8s/charts/forge-runtime/templates/network.yaml` (`+18/-0` lines — `role == "ci"` stager egress branch only)
2. `src/rust/infrastructure/forge-k8s/tests/ci_planner_stager_egress_contract.rs` (new, `418` lines)

No Rust service/stager code, no `forge-jetstream` chart files, no `forge-ci.yaml` changes needed, and no other roles' templates were modified.

---

## 1. Root Cause Confirmation (Pre-Fix Render Diff: `forge-ci-planner` vs `forge-branch-guardian`)

Commands run on `origin/main` (`4ac12e28c`):
```bash
helm template forge-ci-planner src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-ci.yaml
helm template forge-branch-guardian src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-branch-guardian.yaml
```

### Pod Labels (Both Roles Already Follow the Same `forge-runtime` Convention)

- `Deployment/forge-ci-planner` (`spec.template.metadata.labels`):
  ```yaml
  app.kubernetes.io/name: "forge-ci-planner"
  forge.thedevex.com/role: "ci"
  forge.thedevex.com/jetstream-client: "true"
  ```
- `Deployment/forge-branch-guardian` (`spec.template.metadata.labels`):
  ```yaml
  app.kubernetes.io/name: "forge-branch-guardian"
  forge.thedevex.com/role: "branch-guardian"
  forge.thedevex.com/jetstream-client: "true"
  ```

Neither `forge-branch-guardian`, `forge-event-relay`, nor `forge-github-observer` carries `app.kubernetes.io/name=forge-release-<role>` / `forge.thedevex.com/release-consumer=<role>` (their `app.kubernetes.io/name` is their release name). On the broker ingress side, `NetworkPolicy/forge-jetstream-isolation` (`forge-jetstream/templates/broker.yaml:132-135`) already permits TCP `4222` from any `cicd` pod carrying `forge.thedevex.com/jetstream-client: "true"`, which `runtime.yaml:148-150` already emits whenever `$stagerEnabled` is true.

### NetworkPolicy Diff (Confirmed Row-21 Root Cause)

- **Pre-fix `NetworkPolicy/forge-ci-planner-runtime`** (`network.yaml:132-134` fell into `{{- else }} egress: []`):
  ```yaml
  # Source: forge-runtime/templates/network.yaml
  apiVersion: networking.k8s.io/v1
  kind: NetworkPolicy
  metadata:
    name: forge-ci-planner-runtime
  spec:
    podSelector:
      matchLabels:
        app.kubernetes.io/name: "forge-ci-planner"
        forge.thedevex.com/role: "ci"
    policyTypes: [Ingress, Egress]
    ingress:
      - from:
          - podSelector:
              matchLabels:
                forge.thedevex.com/role: branch-guardian
        ports:
          - {protocol: TCP, port: 18092}
    egress: []
  ```
- **Working `NetworkPolicy/forge-branch-guardian-runtime`** (`network.yaml:32-49`, shared with `event-relay`; `github-observer` uses the same `((.Values.ownedRelease | default dict).stager | default dict).enabled` gate at `network.yaml:91-98`):
  ```yaml
  apiVersion: networking.k8s.io/v1
  kind: NetworkPolicy
  metadata:
    name: forge-branch-guardian-runtime
  spec:
    podSelector:
      matchLabels:
        app.kubernetes.io/name: "forge-branch-guardian"
        forge.thedevex.com/role: "branch-guardian"
    policyTypes: [Ingress, Egress]
    ingress: []
    egress:
      - to:
          - podSelector:
              matchLabels:
                app.kubernetes.io/name: forge-jetstream
        ports:
          - {protocol: TCP, port: 4222}
      - to:
          - namespaceSelector:
              matchLabels:
                kubernetes.io/metadata.name: kube-system
            podSelector:
              matchLabels:
                k8s-app: kube-dns
        ports:
          - {protocol: UDP, port: 53}
          - {protocol: TCP, port: 53}
      # (+ guardian-specific ciHostCidrs, githubCidrs, runnerCidrs)
  ```

Because `forge-ci-planner-runtime` had `policyTypes: [Ingress, Egress]` with `egress: []` and no `egress` branch for `role == "ci"`, Kubernetes denied all outbound TCP `4222` to `forge-jetstream` and UDP/TCP `53` to `kube-dns` from `forge-ci-planner`.

---

## 2. Chart Fix & Post-Fix Rendered `forge-ci-planner-runtime` NetworkPolicy

Added a `role == "ci"` stager-gated branch in `src/resources/deploy/k8s/charts/forge-runtime/templates/network.yaml` mirroring `event-relay`/`branch-guardian`'s JetStream + `kube-dns` egress block and `github-observer`'s `((.Values.ownedRelease | default dict).stager | default dict).enabled` gate:

```yaml
  {{- else if and (eq .Values.role "ci") (((.Values.ownedRelease | default dict).stager | default dict).enabled) }}
  egress:
    - to:
        - podSelector:
            matchLabels:
              app.kubernetes.io/name: forge-jetstream
      ports:
        - {protocol: TCP, port: 4222}
    - to:
        - namespaceSelector:
            matchLabels:
              kubernetes.io/metadata.name: kube-system
          podSelector:
            matchLabels:
              k8s-app: kube-dns
      ports:
        - {protocol: UDP, port: 53}
        - {protocol: TCP, port: 53}
```

### Post-Fix Rendered `NetworkPolicy/forge-ci-planner-runtime` (`helm template forge-ci-planner ... -f forge-ci.yaml`)

```yaml
# Source: forge-runtime/templates/network.yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: forge-ci-planner-runtime
spec:
  podSelector:
    matchLabels:
      app.kubernetes.io/name: "forge-ci-planner"
      forge.thedevex.com/role: "ci"
  policyTypes: [Ingress, Egress]
  ingress:
    - from:
        - podSelector:
            matchLabels:
              forge.thedevex.com/role: branch-guardian
      ports:
        - {protocol: TCP, port: 18092}
  egress:
    - to:
        - podSelector:
            matchLabels:
              app.kubernetes.io/name: forge-jetstream
      ports:
        - {protocol: TCP, port: 4222}
    - to:
        - namespaceSelector:
            matchLabels:
              kubernetes.io/metadata.name: kube-system
          podSelector:
            matchLabels:
              k8s-app: kube-dns
      ports:
        - {protocol: UDP, port: 53}
        - {protocol: TCP, port: 53}
```

- Planning-mode bind (`ConfigMap/forge-ci-planner` `config.json`: `"mode":"planning"`, `"bind_addr":"127.0.0.1:8792"`, `"token_file":"/opt/forge/private/operator.token"`, no `order2_command`) is unchanged.
- Order-2 ingress (`branch-guardian` -> TCP `18092`) is unchanged.
- When `ownedRelease.stager.enabled=false`, `forge-ci-planner-runtime` retains `egress: []`.

---

## 3. CI Stager JetStream Credentials & Broker User Verification

Verified from both `helm template forge-ci-planner ... -f forge-ci.yaml` and `helm template forge-jetstream ... -f forge-jetstream.yaml` (plus `forge-jetstream-streams.yaml`) that CI's stager JetStream credentials and user wiring are **already declared identically to the working roles** (`branch-guardian`, `event-relay`, `github-observer`); no credential/secret edits were needed:

1. **Overlay (`forge-ci.yaml:13-16`):**
   - `natsUrl: nats://forge-jetstream.cicd.svc.cluster.local:4222`
   - `natsSecret: forge-jetstream-release-ci`
2. **Rendered `Deployment/forge-ci-planner` (`release-stager` sidecar & volumes):**
   - Pod label: `forge.thedevex.com/jetstream-client: "true"`
   - Env: `FORGE_ROLE="ci"`, `FORGE_STAGER_NATS_URL="nats://forge-jetstream.cicd.svc.cluster.local:4222"`, `FORGE_STAGER_NATS_CREDS_DIR="/run/forge-stager-nats"`
   - Mount: `{name: stager-nats, mountPath: /run/forge-stager-nats, readOnly: true}`
   - Volume: `secretName: "forge-jetstream-release-ci"`, `defaultMode: 0440`, items `username` and `password`
3. **Rendered `forge-jetstream` chart (namespace `cicd`):**
   - `Secret/forge-jetstream-release-ci` in `cicd` (`username: "cmVsZWFzZS1jaQ=="` = `release-ci`, non-empty `password`)
   - `StatefulSet/forge-jetstream` env `FORGE_JS_RELEASE_CI_PASSWORD` from `Secret/forge-jetstream-release-ci` key `password`
   - `ConfigMap/forge-jetstream` (`nats-server.conf`):
     ```
     user: "release-ci"
     password: $FORGE_JS_RELEASE_CI_PASSWORD
     permissions: {
       publish: ["$JS.API.STREAM.INFO.FORGE_RELEASES", "$JS.API.CONSUMER.INFO.FORGE_RELEASES.ci", "$JS.API.CONSUMER.MSG.NEXT.FORGE_RELEASES.ci", "$JS.ACK.FORGE_RELEASES.ci.>"]
       subscribe: ["_INBOX.FORGE.RELEASE.CI.>", "_INBOX.stager.ci.>"]
     }
     ```
   - `forge-jetstream-streams.yaml`: includes `- ci` under `release_consumers`.

---

## 4. Byte-Identity Verification Across Every Other Mission Control Overlay

Captured `helm template` renders for all 30 Helm-rendered overlays under `src/resources/deploy/k8s/environments/mission-control/` (using the exact chart/release/namespace mapping from `iac_alignment_contract.rs`) both before and after the `network.yaml` change, and diffed every overlay:

- **24 overlays literally 100% byte-identical:**
  `forge-agy-coverage`, `forge-agy-proxy-smoke`, `forge-base`, `forge-branch-guardian`, `forge-cargo-target-gc`, `forge-codex-coverage`, `forge-codex-proxy-smoke`, `forge-codex-workbench`, `forge-event-relay`, `forge-github-observer`, `forge-grok-coverage`, `forge-grok-proxy-smoke`, `forge-host-firewall`, `forge-image-gc`, `forge-mac-egress`, `forge-mcp`, `forge-muse-proxy-smoke`, `forge-muse-workbench`, `forge-owned-release-claims`, `forge-pod-gc`, `forge-portal`, `forge-release-orchestrator`, `forge-source-agent`, `forge-workspace-supervisor`.
- **5 overlays byte-identical across every non-random resource (differing only in Helm `randAlphaNum` Secret `data` values):**
  `forge-github-ingress`, `forge-jetstream`, `forge-pg-proxy`, `mcp-postgres`, `postgres-manager`.
- **3 non-Helm declarations untouched:**
  `forge-jetstream-streams`, `forge-release-ref-access`, `postgres16`.
- **1 overlay changed:** `forge-ci` — unified diff limited exclusively to `NetworkPolicy/forge-ci-planner-runtime` `spec.egress` (`egress: []` -> JetStream TCP `4222` + `kube-dns` UDP/TCP `53`).

---

## 5. Verification Evidence (Fail-First, Contract Tests, Full `forge-k8s` Suite, Static Guards)

All Cargo test commands used `CARGO_TARGET_DIR=/tmp/target-agy-ci-planner-stager-egress --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked`.

| Check | Command | Result |
| --- | --- | --- |
| **Fail-first (pre-fix)** | `cargo test ... -p forge-k8s --test ci_planner_stager_egress_contract -- --nocapture` (against unmodified `network.yaml`) | **FAILED as expected** (`1 passed; 1 failed`): `ci_planner_overlay_permits_stager_jetstream_egress_and_preserves_planning_bind` panicked at `assert_ci_planner_jetstream_egress`: `NetworkPolicy/forge-ci-planner-runtime lacks TCP 4222 egress rule to podSelector app.kubernetes.io/name=forge-jetstream (egress=[])` |
| **Post-fix focused contracts** | `cargo test ... -p forge-k8s --test ci_planner_stager_egress_contract --test iac_alignment_contract --test guardian_ci_env_contract -- --nocapture` | **PASS**: `ci_planner_stager_egress_contract` (`2 passed; 0 failed`), `guardian_ci_env_contract` (`2 passed; 0 failed`), `iac_alignment_contract` (`2 passed; 0 failed`) |
| **Formatting** | `rustfmt --check src/rust/infrastructure/forge-k8s/tests/ci_planner_stager_egress_contract.rs` | **PASS** (exit 0) |
| **Full `forge-k8s` suite (unit + component + contracts)** | `cargo test ... -p forge-k8s --no-fail-fast` | **PASS**: 45 test targets, **209 passed, 0 failed, 21 ignored** |
| **Helm-ignored observer/supervisor chart check** | `cargo test ... -p forge-k8s --test workspace_supervisor_chart -- --include-ignored` | **PASS**: 3 passed, 0 failed |
| **Static repo guards** | `make check-process-exec check-deps` | **PASS**: `Process-exec guard: 0 error(s) (2448 files scanned)`, `31 workspace packages satisfy the direct dependency policy`, `29 in-memory negative architecture fixtures rejected`, `40 independently resolved consumer profiles` |

### Disclosed Pre-Existing Non-Blocking Items Outside This Fence
- Running `owned_pvc_stager_chart -- --include-ignored` (ignored by default) hit a pre-existing unrelated assertion at `owned_pvc_stager_chart.rs:345` expecting `storageClassName == "forge-workspace-local"` where `forge-owned-release-claims` now renders `"forge-release-manual-projection"` (2 passed, 1 failed).
- `make check-file-lines` reports 5 pre-existing files over 999 lines (`stager.rs`, `coding_defects.rs`, `stager_tests.rs`, `forge-k8s.rs`, `worker.rs`); our new test file is `418` lines.

---

## 6. Adjacent Out-of-Fence Observation

`forge-ci.yaml` also configures `ownedRelease.stager.dispatchOrigin: http://192.168.4.162:18083` so `release-stager` can emit `release.service.restart_request@1` to the Mission Control runner front door after staging a release onto `/owned`. Consistent with `forge-event-relay` (`network.yaml:32-49`), this fix intentionally limits `forge-ci-planner-runtime` egress to JetStream TCP `4222` + `kube-dns` UDP/TCP `53` and does not add an unrequested `192.168.4.162/32:18083` CIDR rule; if live fan-out later blocks on `restart_request` delivery after staging succeeds, both `ci` and `event-relay` will need runner-dispatch `18083` egress in a follow-up slice.

---

Verdict: PASS
