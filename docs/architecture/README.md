# Forge architecture

The [Rust workspace index](../../src/rust/README.md) owns source structure,
API ownership and dependency direction. The [implementation overview](../design/implementation-status.md)
connects those capabilities to the Portal, runtime and deployment boundaries.

## Current architecture

- [Framework blueprint](forge-framework-blueprint.md), [registrars](bootstrap-registrars.md), [dependency injection](dependency-injection.md) and [module authoring](module-authoring.md) describe the typed construction model.
- [Coding workflow](coding-admission.md), [content identity](content-identity.md), [event delivery](event-stream-delivery-contract.md) and [Muse admission](muse-agent.md) describe the runtime boundaries.
- [Verification pipeline](ci-pipeline.md), [stage evidence](ci-stage-evidence.md) and [protected release](release-procedure.md) describe delivery.
- [Remote IDE](../../src/rust/ide/README.md) and [applications](../../src/rust/applications/README.md) describe the source and Portal composition.
- [Diagrams](../diagrams/README.md) and [proposals](../proposals/README.md) provide supporting views with their source or design scope.

## Historical references

The catalog also retains migration records, earlier provider contracts and
system plans. Read their recorded source and evidence dates alongside the
current workspace guides. The system inventory is legacy systemd configuration
used by `forge-services`. Use the infrastructure guide and deployment manifests
for the current source and configured role boundaries.

<!-- catalog:start -->
## Catalog

- [agent-quota-handoff.md](agent-quota-handoff.md)
- [analysis-and-design.md](analysis-and-design.md)
- [automation-takeover.md](automation-takeover.md)
- [bootstrap-registrars.md](bootstrap-registrars.md)
- [ci-pipeline.md](ci-pipeline.md)
- [ci-stage-evidence.md](ci-stage-evidence.md)
- [code-specification-sheet.md](code-specification-sheet.md)
- [coding-admission.md](coding-admission.md)
- [content-identity.md](content-identity.md)
- [crate-dependency-tree.md](crate-dependency-tree.md)
- [decisions.md](decisions.md)
- [dependency-injection.md](dependency-injection.md)
- [event-stream-delivery-contract.md](event-stream-delivery-contract.md)
- [external-agent-workflow.md](external-agent-workflow.md)
- [forge-bdd-saga-receipts.md](forge-bdd-saga-receipts.md)
- [forge-ci-common.md](forge-ci-common.md)
- [forge-framework-blueprint.md](forge-framework-blueprint.md)
- [forge-ide-system-inventory.yaml](forge-ide-system-inventory.yaml)
- [forge-model-round2-scene-sync.md](forge-model-round2-scene-sync.md)
- [forge-module-stitch-scaffold.md](forge-module-stitch-scaffold.md)
- [forge-post-merge-verification.md](forge-post-merge-verification.md)
- [forge-postgres-inference-dispatch.md](forge-postgres-inference-dispatch.md)
- [forge-postgres-module-blueprint.md](forge-postgres-module-blueprint.md)
- [forge-system-plan.md](forge-system-plan.md)
- [forge-system-sources.md](forge-system-sources.md)
- [foundation-contracts.md](foundation-contracts.md)
- [foundation-interfaces.md](foundation-interfaces.md)
- [framework-dsl.md](framework-dsl.md)
- [grok-coding-provider.md](grok-coding-provider.md)
- [module-authoring.md](module-authoring.md)
- [muse-agent.md](muse-agent.md)
- [muse-code-provider.md](muse-code-provider.md)
- [peer-workspace-migration-plan.md](peer-workspace-migration-plan.md)
- [release-procedure.md](release-procedure.md)
- [remote-node-info.md](remote-node-info.md)
- [reuse-map.md](reuse-map.md)
- [sub-compartments.md](sub-compartments.md)
- [templates/forge-module-scaffold/README.md](templates/forge-module-scaffold/README.md)
- [templates/forge-module-scaffold/src/assembly.rs](templates/forge-module-scaffold/src/assembly.rs)
- [templates/forge-module-scaffold/src/bridge.rs](templates/forge-module-scaffold/src/bridge.rs)
- [templates/forge-module-scaffold/src/lib.rs](templates/forge-module-scaffold/src/lib.rs)
- [templates/forge-module-scaffold/src/port.rs](templates/forge-module-scaffold/src/port.rs)
- [templates/forge-module-scaffold/tests/consumer_smoke.rs](templates/forge-module-scaffold/tests/consumer_smoke.rs)
<!-- catalog:end -->
