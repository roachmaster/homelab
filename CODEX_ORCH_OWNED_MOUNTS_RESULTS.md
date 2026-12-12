# Release orchestrator cross-namespace owned storage

Base `692729e5ff629ff1de2d3ffac4228a3850ad4596` on `feature/codex`.

- **Fail-first.** The focused topology suite against the pinned base chart
  exited 101 with five passes and one failure. The new test rejected the
  orchestrator's hostPath volumes. The same suite with the chart and overlay
  from `d31a84161` also exited 101 with five passes and one failure. Portal
  supplied `forge-portal-owned` where the test required
  `forge-portal-owned-projection`.
- **Helm and focused suite.** Both Mission Control overlays rendered with
  release namespace `cicd`. The orchestrator uses four direct claims and
  four static projection claims, with zero hostPath volumes and zero
  duplicate dynamic claims in `cicd`. Each pair of PVs reserves its
  respective claims and points to the same role directory on
  `mission-control`. The render retained the read-only
  `forge-release-binaries` distribution claim, JetStream client label, and
  UID 10082. `cargo test -p forge-k8s --test release_orchestrator_chart`
  passed all six tests.
- **Full suite.** `cargo test -p forge-k8s --no-fail-fast` reported 200
  passes, 21 ignored, and the sole permitted failure,
  `setup_runner_mints_disjoint_release_tokens_and_units_load_them`. The
  same test failed before edits on the pinned main revision with
  `setup-runner.sh does not mint mac-node-artifact-fetch.token`.
- **Explicit ignored-test check.** Running `owned_pvc_stager_chart` with
  `--ignored` exposed an old expectation at line 193 that every owned claim
  use `forge-workspace-local`. The four static claims now use
  `forge-release-manual-projection`. That test file is outside the edit
  fence. The default suite skips the test.
- **Operator bootstrap.** On `mission-control`, create the `portal`, `mcp`,
  `source-agent`, and `pg-proxy` directories under
  `/var/lib/forge-release/owned/` before starting either consumer.
  Kubelet requires a directory-backed local PV's source path to exist
  before mounting it. The stager can create subdirectories after the mount.
  Set filesystem permissions for both the service stager and the
  orchestrator (UID 10082), accounting for their different group IDs.
  Verify that any existing source PVCs are still Pending, unused, and have
  no backing volume, then recreate those four PVCs from the updated claims
  overlay. Kubernetes rejects an in-place storage-class change. Verify
  the paired bindings and shared read/write access on the node before
  rollout. This change was verified with Helm and Cargo.
  [Kubelet local-volume implementation](https://raw.githubusercontent.com/kubernetes/kubernetes/v1.35.0/pkg/volume/local/local.go)
  [Kubernetes PV and PVC documentation](https://kubernetes.io/docs/concepts/storage/persistent-volumes/)
- **History and cleanup.** The failed commit `d31a84161` is outside the
  branch history. Removed the dedicated Cargo target and verified checkout
  targets were absent. Preserved the shared crate registry and pre-existing
  untracked files.

Verdict: PASS
