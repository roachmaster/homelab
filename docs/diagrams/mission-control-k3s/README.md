# Mission Control K3s diagrams

## Components

[![Mission Control K3s components and architecture paths](components.svg)](components.svg)

The component diagram shows selected roles in the application, database, delivery
and system namespaces. Cards show Deployment or StatefulSet ready replicas.
The status bars count PVCs by phase and the data cards show their selected
claims. A missing object displays **Not in snapshot**. Request and event paths
come from the Forge composition and source contracts. The snapshot captures
resource status. It does not trace traffic or establish service health.

The [infrastructure guide](../../../src/rust/infrastructure/README.md),
[Portal host](../../../src/rust/applications/forge-portal-web/HOST.md),
[PostgreSQL manager configuration](../../../src/resources/deploy/k8s/environments/mission-control/postgres-manager.yaml)
and [event relay](../../../src/rust/runtime/forge-postgres/src/bin/forge-event-relay.rs)
describe the selected paths.

## Workload inventory

[![Mission Control K3s workload inventory](workloads.svg)](workloads.svg)

The diagram is generated from an [allowlisted resource report](report.json).
It groups all namespaces, shows deployment ready versus desired replicas, and
counts all pods by Kubernetes phase. It lists running stateful, daemon and
standalone pods separately and names failed, pending, unknown and unready pods.
The report retains each observed pod, including completed jobs. Pod phases and
replica readiness describe the capture window. They do not establish service
health or network dependencies.

## Render both views from the saved snapshot

From the repository root, run:

```sh
cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked \
  -p forge-doc-tools -- k3s-diagram \
  docs/diagrams/mission-control-k3s/report.json \
  docs/diagrams/mission-control-k3s/workloads.svg
cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked \
  -p forge-doc-tools -- k3s-components \
  docs/diagrams/mission-control-k3s/report.json \
  docs/diagrams/mission-control-k3s/components.svg
```

The renderer runs offline through the Forge Core documentation-tools registry,
factory and filesystem port. It validates the
[versioned report](../../../src/rust/authoring/forge-doc-tools/src/k3s/report.rs),
projects it onto the [Forge template schema](../../../src/rust/authoring/forge-doc-tools/src/k3s/schema.rs)
and renders the [workload SVG template](../../../src/rust/authoring/forge-doc-tools/resources/k3s/workloads.svg.forge).
The component view has a separate [schema and projection](../../../src/rust/authoring/forge-doc-tools/src/k3s/components.rs)
and [component SVG template](../../../src/rust/authoring/forge-doc-tools/resources/k3s/components.svg.forge).
The same report and template produce byte-identical SVG.

## Refresh from the Mac

Use Python 3, `kubectl` and the local Mission Control kubeconfig. Capture a new
report first, then run both render commands above.

```sh
python3 src/rust/authoring/forge-doc-tools/resources/k3s/capture.py \
  --kubeconfig "$HOME/.kube/mission-control.yaml" \
  --output docs/diagrams/mission-control-k3s/report.json
```

The collector makes read-only list calls for namespaces, deployments, StatefulSets,
pods, persistent volume claims and CronJobs. It projects resource names, replica
counts, pod phases and readiness, controller kinds and PVC phases. The calls can observe changes at different times. Keep the
kubeconfig outside the repository. Review and update the report and both SVGs together.
