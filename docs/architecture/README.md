# Forge architecture

The [current system picture](../design/implementation-status.md) separates the live schema40/services snapshot
from the consolidated ABI16/schema41 source in
[draft PR29](https://github.com/roachmaster/homelab/pull/29). The event/API runner
is stopped and boot-disabled while other coding/delivery services remain active.
The [roadmap](../roadmap/forge-framework.md) prioritizes integrated source qualification, main-scoped
acceptance and a coordinated rollout before broader platform expansion.
Historical release records retain their dates and are not current health claims.

## Current design references

- [Jenkins I/O client and Forge CLI](forge-ci-common.md): optional typed adapter, factory/provider wiring, token authentication and bounded operations.
- [Single tested release procedure](release-procedure.md): pre-checked merge, temporary branch cleanup, and portal deployment runbook.
- [Authorized takeover when automation stops](automation-takeover.md): owner-only direct takeover lock, actor/state recording, and Muse stall-waiting contract.
- [Generated browser boundary](../proposals/forge-ide-ui.md), [portal Home](../proposals/forge-portal-landing.md), [managed editing](../proposals/forge-ide-inline-edit.md).
- [Chat/Mail PostgreSQL dispatch](forge-postgres-inference-dispatch.md), [service inventory](forge-ide-system-inventory.yaml).
- [Game framework](../proposals/forge-game-engine.md), [physics](../proposals/forge-game-physics.md), [asset pipeline](../proposals/forge-game-asset-pipeline.md), [snapshot](../proposals/forge-game-snapshot.md), [debug/trace](../proposals/forge-game-debug.md), [replay](../proposals/forge-game-debug.md#full-replay-and-historical-assets), [worker ownership](../proposals/forge-worker-ownership.md).
- [Implementation roadmap](../roadmap/forge-framework.md), [source component and transition contracts](../design/forge-ide-components/README.md), [current layouts](../design/forge-ide-wireframes/README.md).

## Coding-agent dispatch and usage

[Source content and verification identity](content-identity.md) separates task
UUIDs, canonical artifact digests and frozen policy/generation snapshots. Its
[portal reader](https://portal.thedevex.com/design/content-identity) includes
data, component and native/external sequence views. Content-v2 is selected
explicitly; historical v1 work and exact-candidate CI/publication remain intact.

[Task correlation and event envelopes](../proposals/forge-task-event-envelope.md)
documents implemented M21 trace identities and the ABI12 bounded task reader.
The full correlation and every typed event are available through explicit paging;
live activation remains release-controlled.

[External author and native reviewer SDLC](external-agent-workflow.md)
documents the implemented M22 Muse database → native Codex review → Jenkins →
trusted merge flow, including bounded revision, cancellation and lost-ack recovery.

[Current coding-agent workflow](coding-admission.md) covers the implemented Agents UI, typed Work destinations, immutable policy/recipe, isolated native workers, scoped execute-only database roles, result paging and legacy explicit review/resume plus configured automatic workflows. Work/Usage remain independently opt-in; this source checkpoint does not claim live deployment.

[Dispatch sequences](../proposals/forge-coding-agent-dispatch.md) retain ownership/lifecycle/completion/takeover diagrams with current source mapping. [Agent usage](../proposals/forge-agent-usage.md) separates supported provider allowance/account activity from Forge project token/runtime totals. Codex metadata is supported; Antigravity headless allowance is explicitly unsupported. Refresh performs metadata only and never automatically resumes a quota-blocked task.

## Contracts and construction

[Bootstrap/registrars](bootstrap-registrars.md) · [Dependency injection](dependency-injection.md) · [Module authoring](module-authoring.md) · [Foundation contracts](foundation-contracts.md) · [Foundation interface sketches](foundation-interfaces.md) · [DSL semantics](framework-dsl.md) · [Analysis/design method](analysis-and-design.md) · [Reuse map](reuse-map.md).

Current synchronous core, native/remote adapters, authenticated durable job capability and managed file operations have concrete implementations. Broader federation, generic remote scheduling, full DSL automation and bootable-kernel ambitions remain proposals. The Rust durable jobs store and the Python/PostgreSQL inference/build queues are different implementations with different ownership.

The [PostgreSQL/queue split](../proposals/postgres-queue-split.md) is also an
unimplemented proposal. No broker or orchestration microservice is enabled by
that document; existing database leases, committed state and scoped coordinator
admissions remain the current delivery boundary.

## Evidence and historical plans

[Mermaid implementation/proposal gallery](../diagrams/mermaid/README.md) · [C4/DOT architecture views](../diagrams/README.md) · [Remote node proof](remote-node-info.md) · [Remote IDE record](../proposals/remote-ide.md) · [Hosted system plan](forge-system-plan.md) · [Source ledger](forge-system-sources.md) · [Decisions](decisions.md).

Retained PDFs and original schematic views are dated records. Current source/API guides, source/configuration audits and fresh validation records establish present behavior. A plan, picture or successful localhost fixture does not establish production enablement.

<!-- catalog:start -->
## Catalog

Every file in this section:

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
- [forge-system-plan.md](forge-system-plan.md)
- [forge-system-sources.md](forge-system-sources.md)
- [foundation-contracts.md](foundation-contracts.md)
- [foundation-interfaces.md](foundation-interfaces.md)
- [framework-dsl.md](framework-dsl.md)
- [grok-coding-provider.md](grok-coding-provider.md)
- [module-authoring.md](module-authoring.md)
- [muse-agent.md](muse-agent.md)
- [muse-code-provider.md](muse-code-provider.md)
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
