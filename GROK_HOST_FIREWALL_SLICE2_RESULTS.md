# Queued Slice 2 — forge_k3s host-firewall reconciler

No pre-existing results file for this slice, so there was no Verdict line to delete. No partial Slice 2 work was in the tree. `feature/grok` was reset onto `origin/main` at `e57dfc02c6b1ae09a4fb4030589f8809785919c2` (merge of PR #151, the forge-base:latest convergence) before the edits.

Nothing was applied to the live Mission Control host or the live cluster.

## Per-area changes

### 1. Base image — `ebce4ebd7`

`containerfile()` in `src/rust/infrastructure/forge-k8s/src/base_image/lifecycle.rs` installs `nftables` in the existing `apt-get install` of the forge-base recipe. The rest of the recipe is unchanged. `environments/mission-control/forge-base.yaml` adds an `nft --version` smoke check named `nft`, so a base image without a working `nft` fails its own gate.

### 2. Reconciler — `22529e92e`

`forge_k8s::host_firewall` and `src/bin/forge-host-firewall.rs`. Every `nft` invocation goes through `ProcessOps` (`/usr/sbin/nft`); there is no `Command::new`.

- Self-lockout: `Policy::check_lockout` walks the declared input chains against the `preserve` probes in the policy YAML and returns `HostFirewallError::SelfLockout` before any `nft` process runs.
- Shadow cleanup: tables in the `ip` and `inet` families that repeat the declared name, are a `forge_k3s` name variant, duplicate its rules, or reject/drop its declared destination ports are deleted. Tables owned by kube-proxy, flannel, CNI, or the standard filter/nat/mangle/raw/security names are left alone.
- Counter-blind diff: `nft --json list ruleset` is normalized by dropping handles, counter expressions, and metainfo. A table that differs only by counters or handles is converged and is not applied.
- Atomic apply: one `nft -f -` transaction. Shadow deletes, when needed, share that transaction with `add`/`flush` plus the whole declared table. There is no sequence of individual rule edits.

Addresses, ports, and the table identity come from the policy YAML. The Rust sources under `host_firewall/` and the binary contain no copy of `192.168.4.95`, `6443`, or `10250`.

### 3. Build, chart, and declared policy — `5820b666f`

`charts/forge-runtime-build/templates/job.yaml` gains the `host-firewall` role (`forge-k8s` / `forge-host-firewall`).

`charts/forge-host-firewall` and `environments/mission-control/forge-host-firewall.yaml` declare:

- `hostNetwork: true`, pinned to node `mission-control`
- an unprivileged init container (`runAsNonRoot`, `runAsUser: 10083`, `capabilities.drop: [ALL]`) that stages `/distribution/current/bin/forge-host-firewall`
- the reconciler container `runAsUser: 0` with `capabilities.drop: [ALL]` and `capabilities.add: [NET_ADMIN]`
- `automountServiceAccountToken: false`
- a `ValidatingAdmissionPolicy` (`forge-host-firewall-shape`) that denies pods and deployments of this role unless that shape holds

The declared ruleset is `table inet forge_k3s`. The accept `ip saddr 192.168.4.95 tcp dport { 6443, 10250 } accept` sits after the loopback and `cni0` accepts and ahead of `tcp dport { 6443, 10250 } reject`. `preserve` names SSH (`tcp/22`) and the API server on `lo` (`tcp/6443`) so the lockout check is data, not a Rust constant.

### 4. Contracts and BDD — `7edcb6306`

`forge-host-firewall` is registered in `tests/iac_alignment_contract.rs` and `tests/no_hardcoded_shas_contract.rs` (environment image list, chart values scan, and both Helm render lists).

`forge-scene` feature `features/forge_host_firewall.feature` with steps in `tests/bdd_forge_host_firewall.rs` covers counter-only convergence, apply-on-drift as one transaction, self-lockout refusal, and shadow-table cleanup. The test target is `bdd_forge_host_firewall`.

## Gate outcomes

Toolchain: rustc 1.97.1 (8bab26f4f 2026-07-14), cargo 1.97.1 (c980f4866 2026-06-30), helm v4.3.2+g8346aaa. `CARGO_HOME=/workspace/coverage/cargo`, `RUSTUP_HOME=/usr/local/rustup`.

- `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s` — pass, exit 0. Includes `mission_control_iac_uses_tag_identity_tracks_mac_egress_and_retires_swept_ci_manifests` and `mission_control_environment_overlays_contain_zero_hardcoded_shas_and_zero_latest_tags` with the new registrations, plus the six `host_firewall` unit tests.
- The two Helm contract tests marked `#[ignore]` were also run, because helm is installed: `helm_renders_tag_identified_mission_control_declarations_and_rejects_foreign_latest` and `helm_renders_tag_only_mission_control_releases_without_hardcoded_shas` — both pass.
- `cargo test --manifest-path src/rust/authoring/Cargo.toml -p forge-scene --test bdd_forge_host_firewall` — pass, 1 test, 4 scenarios.
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- check-core-layers` — `Core layer check: 0 error(s)`.
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- check-process-exec` — `Process-exec guard: 0 error(s) (2395 files scanned, 7 allowlisted sites across 6 files)`.
- Helm render of the chart:

```
helm template forge-host-firewall src/resources/deploy/k8s/charts/forge-host-firewall -n mission-control -f src/resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml
```

Exit 0. The rendered Deployment has `hostNetwork: true`, the unprivileged `stage-reconciler` init container, the root `reconcile` container with only `NET_ADMIN`, and `automountServiceAccountToken: false`. The policy ConfigMap contains the `192.168.4.95` accept ahead of the reject. The build role also renders: the job args are `-p forge-k8s --bin forge-host-firewall`.

## Not run, and why

- No `nft` apply and no Helm install against the live Mission Control host or the live cluster. This slice lands the component and the declaration; Muse performs the rollout.
- Opt-in live k3s smoke (`FORGE_K8S_LIVE_SMOKE=1`), protected JetStream tests, and the other `#[ignore]` Helm renders (workbench, rc-smoke, pod-gc hygiene, workspace supervisor) were left ignored. They need a live cluster, disposable JetStream, or were outside this slice. The two contract Helm renders that now include this chart were run and passed.

Working tree was clean on `feature/grok` at the results commit, parent `7edcb6306`.

## Reconfirmation

A previous run had already landed the four area commits above and a Verdict line. That Verdict line was deleted before this pass. The implementation was left as committed; the gates were re-run on toolchain rustc 1.97.1 (8bab26f4f 2026-07-14), cargo 1.97.1 (c980f4866 2026-06-30), helm v4.3.2+g8346aaa, with `CARGO_HOME=/workspace/coverage/cargo` and `RUSTUP_HOME=/usr/local/rustup`.

- `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s` — pass, exit 0. Includes the six `host_firewall` unit tests, `mission_control_iac_uses_tag_identity_tracks_mac_egress_and_retires_swept_ci_manifests`, and `mission_control_environment_overlays_contain_zero_hardcoded_shas_and_zero_latest_tags`.
- The two Helm contract tests marked `#[ignore]` were run again because helm is installed: `helm_renders_tag_identified_mission_control_declarations_and_rejects_foreign_latest` and `helm_renders_tag_only_mission_control_releases_without_hardcoded_shas` — both pass.
- `cargo test --manifest-path src/rust/authoring/Cargo.toml -p forge-scene --test bdd_forge_host_firewall` — pass, 1 test, 4 scenarios (`host_firewall_reconciler_scenarios`).
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- check-core-layers` — `Core layer check: 0 error(s)`.
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- check-process-exec` — `Process-exec guard: 0 error(s) (2395 files scanned, 7 allowlisted sites across 6 files)`.
- Helm render, exit 0:

```
helm template forge-host-firewall src/resources/deploy/k8s/charts/forge-host-firewall -n mission-control -f src/resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml
```

The rendered Deployment still has `hostNetwork: true`, the unprivileged `stage-reconciler` init container (`runAsUser: 10083`, `capabilities.drop: [ALL]`), the root `reconcile` container with `capabilities.drop: [ALL]` and `capabilities.add: [NET_ADMIN]`, and `automountServiceAccountToken: false`. The policy ConfigMap still has `ip saddr 192.168.4.95 tcp dport { 6443, 10250 } accept` ahead of `tcp dport { 6443, 10250 } reject`. The `host-firewall` build role still renders `-p forge-k8s --bin forge-host-firewall`. Rust under `host_firewall/` and `src/bin/forge-host-firewall.rs` still has no copy of `192.168.4.95`, `6443`, or `10250`.

Nothing was applied to the live Mission Control host or the live cluster. Opt-in live k3s smoke, protected JetStream tests, and the other `#[ignore]` Helm renders stayed ignored.

Verdict: PASS
