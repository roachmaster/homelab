# Mission Control K3s workloads

[![Mission Control K3s workload inventory](workloads.svg)](workloads.svg)

The diagram is generated from an [allowlisted resource report](report.json).
It groups all namespaces, shows deployment ready versus desired replicas, and
counts all pods by Kubernetes phase. It lists running stateful, daemon and
standalone pods separately and names failed, pending, unknown and unready pods.
The report retains each observed pod, including completed jobs. Pod phases and
replica readiness describe the capture window. They do not establish service
health or network dependencies.

## Render the saved snapshot

From the repository root, run:

```sh
cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked \
  -p forge-doc-tools -- k3s-diagram \
  docs/diagrams/mission-control-k3s/report.json \
  docs/diagrams/mission-control-k3s/workloads.svg
```

The renderer runs offline through the Forge Core documentation-tools registry,
factory and filesystem port. It validates the
[versioned report](../../../src/rust/authoring/forge-doc-tools/src/k3s/report.rs),
projects it onto the [Forge template schema](../../../src/rust/authoring/forge-doc-tools/src/k3s/schema.rs)
and renders the [SVG template](../../../src/rust/authoring/forge-doc-tools/resources/k3s/workloads.svg.forge).
The same report and template produce byte-identical SVG.

## Refresh from the Mac

Use Python 3, `kubectl` and the local Mission Control kubeconfig. Capture a new
report first, then run the render command above.

```sh
python3 src/rust/authoring/forge-doc-tools/resources/k3s/capture.py \
  --kubeconfig "$HOME/.kube/mission-control.yaml" \
  --output docs/diagrams/mission-control-k3s/report.json
```

The collector makes three read-only list calls for namespaces, deployments and
pods. It projects only the names, replica counts, pod phases, pod readiness and
controller kinds. The calls can observe changes at different times. Keep the
kubeconfig outside the repository. Review and update the report and SVG together.
