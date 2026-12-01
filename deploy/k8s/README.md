# Kubernetes (`k3s`) & Helm Capability

This directory contains deployment artifacts for Forge's `forge-k8s` capability and the stateless hello-world proof-loop microservice (`forge-hello-service`).

## Architecture (Zero Shell Scripts)

All cluster bootstrap (`k3s.install`, `helm.install_cli`, `k3s.kubeconfig`, `k3s.namespaces`, `k3s.status`, `k3s.resources`), Helm release management (`helm.template`, `helm.upgrade_install`, `helm.uninstall`, `helm.status`), static contract checks (`helm.contract_check`), and gated smoke verification (`k3s.service_health`, `k3s.live_smoke`) live inside [`src/rust/forge-k8s`](../../src/rust/forge-k8s) as synchronous `Task` implementations orchestrated over typed `IoClient` ports:

- `CliK3sClient` and `CliHelmClient` build explicit `argv` vectors and execute bounded subprocesses through `forge_clients::process::ProcessOps` (`TimeoutPolicy::Bounded`, no `sh -c`, no shell pipes).
- `PreparedGroup` bootstrap registration stages `K3sConfig` and `HelmConfig` (`deploy/k8s/examples/k8s-config.example.yaml`) with zero I/O before `Registry::freeze()`.
- Header-routed `Bridge` admission (`K8sAdmissionPolicy`) enforces caller authentication, namespace allowlists, and mutation authority prior to calling any `IoClient`.
- Kubernetes and Helm remain completely outside `forge-core`, `forge-services`, `forge-terminal` (default features), and `forge-ide`.

## Hello-World Proof Loop

1. Build container image from `deploy/k8s/containers/forge-hello-service.Dockerfile` (multi-stage Rust builder -> non-root UID 10001 runtime exposing `/hello`, `/healthz`, `/readyz`).
2. Pin the immutable image `@sha256:...` digest in `deploy/k8s/charts/forge-hello/values.yaml`.
3. Verify the four test tiers:
   - Tier 1 (`unit_contracts`): validators, argv builders, parsers, `DescribeCommand`, bootstrap & admission rejections.
   - Tier 2 (`component_workflows`): `MemoryProcessClient` + `MemoryFsClient` + `MemoryHttpProbeClient` driving every `forge-k8s` Task.
   - Tier 3 (`static_helm_contract`): static manifest & contract verification (`--ignored` runs real `helm lint`/`helm template` when `helm` is present).
   - Tier 4 (`live_k3s_smoke`): `#[ignore]` live cluster smoke gated by `FORGE_K8S_LIVE_SMOKE=1` with isolated timestamped namespace and confirmed cleanup.
