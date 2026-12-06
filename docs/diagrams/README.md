# Architecture diagrams

For product layout rather than runtime architecture, see the [Forge IDE workbench wireframes](../design/forge-ide-wireframes/README.md): editable SVGs, PNG previews and an interaction spec. They are design-only and do not replace the implementation diagrams.

## Forge IDE component and interaction design

[M26–M28](mermaid/README.md#forge-ide-workbench-decomposition) decompose the wireframes into component ownership, two screen compositions/local navigation and guarded inspection transitions. [Contracts and acceptance](../design/forge-ide-components/README.md) distinguish current Rust phases from proposed controls. No new runtime or endpoints are implemented by these diagrams.

[Forge UML skill](../../.agents/skills/document-forge-uml/SKILL.md) · [Analysis and design workflow](../architecture/analysis-and-design.md)

## Mermaid UML-like views

The [Mermaid gallery](mermaid/README.md) adds editable `.mmd` sources and locally rendered SVGs for implemented contracts, disk bootstrap and typed requests, plus a clearly proposed system milestone view. It includes source/image hashes and a rebuild/drift-check command. **M01–M04 complement the DOT views below; they do not replace them. M05/M06/M08 remain proposed future-foundation views; M07 describes the implemented local counter lifecycle.**

| View | Source | Image |
| --- | --- | --- |
| M01 implemented contracts | [Mermaid](mermaid/m01-contracts.mmd) | [SVG](mermaid/images/m01-contracts.svg) |
| M02 implemented bootstrap | [Mermaid](mermaid/m02-bootstrap.mmd) | [SVG](mermaid/images/m02-bootstrap.svg) |
| M03 implemented typed request | [Mermaid](mermaid/m03-disk-request.mmd) | [SVG](mermaid/images/m03-disk-request.svg) |
| M04 local checkpoint and planned phases | [Mermaid](mermaid/m04-system-phases.mmd) | [SVG](mermaid/images/m04-system-phases.svg) |

| Proposed foundation view | Source | Image |
| --- | --- | --- |
| M05 module boundaries | [Mermaid](mermaid/m05-foundation-modules.mmd) | [SVG](mermaid/images/m05-foundation-modules.svg) |
| M06 typed interfaces | [Mermaid](mermaid/m06-foundation-interfaces.mmd) | [SVG](mermaid/images/m06-foundation-interfaces.svg) |
| M07 implemented local counter lifecycle | [Mermaid](mermaid/m07-job-lifecycle.mmd) | [SVG](mermaid/images/m07-job-lifecycle.svg) |
| M08 remote admission | [Mermaid](mermaid/m08-remote-admission.mmd) | [SVG](mermaid/images/m08-remote-admission.svg) |

These detail [proposed internal modules/contracts](../architecture/foundation-interfaces.md),
not additional implemented crates or deployed services. M07 and diagram07 mark
the local counter subset; the compile-time DAG still shows actual packages.

## Implemented template library

| View | Source | Image |
| --- | --- | --- |
| M09 public renderer integration and application example | [Mermaid](mermaid/m09-template-architecture.mmd) | [SVG](mermaid/images/m09-template-architecture.svg) |
| M10 schema validation, method chaining and output | [Mermaid](mermaid/m10-template-render.mmd) | [SVG](mermaid/images/m10-template-render.svg) |

These describe actual `forge-template` code and examples, not a new deployed app
or terminal command. Read the [captions and limits](mermaid/README.md#implemented-template-renderer).

## C4 and supporting DOT views

The C4 views and durable sequence show a **proposed reference application**, not verified deployed infrastructure. Diagram04 now shows the actual core/capability/local-system normal-dependency graph; diagram06 distinguishes the implemented small registration/assembly slice from later lifecycle. No remote transport is selected or required. The first proof used an in-process driver; the local runnable system now also has a thin terminal adapter. The component view shows the extension point for an input adapter only if a real consumer needs one.

| Diagram | Question | SVG | Editable source |
| --- | --- | --- | --- |
| C4 context | Who uses the assembled system? | [SVG](01-context.svg) | [DOT](01-context.dot) |
| C4 containers | Which application and data store run? | [SVG](02-containers.svg) | [DOT](02-containers.dot) |
| C4 components | What is inside the application host? | [SVG](03-components.svg) | [DOT](03-components.dot) |
| Package dependency DAG | What may import what at compile time? | [SVG](04-package-dependencies.svg) | [DOT](04-package-dependencies.dot) |
| Submission sequence | When is durable acceptance safe? | [SVG](05-submit-sequence.svg) | [DOT](05-submit-sequence.dot) |
| Provider/factory assembly | Who constructs, provides, injects and closes dependencies? | [SVG](06-provider-assembly.svg) | [DOT](06-provider-assembly.dot) |
| Hosted system plan | What is reused, and what comes next locally before remote execution? | [SVG](07-hosted-system-plan.svg) | [DOT](07-hosted-system-plan.dot) |

C4 view boundaries and entity types are labeled directly. Teal highlights core policy/admission; amber marks composition/lifecycle; gray indicates external technology or systems. Dashed component arrows mean construction/lifecycle control; dashed context/container and package arrows mark optional integrations/dependencies. Solid arrows mean the interaction/dependency named by the diagram, not a universal shared arrow meaning.

The provider assembly view is a startup/ownership model, not another C4 container or runtime request router. It now shows bootstrap staging cohesive groups through registrars before construction; the host-owned singleton path is illustrated. Current transient acquisition is an alternative, not eager creation plus a second instance; pools and managed async lifecycle remain later. Dashed arrows in that view denote composition/lifecycle control. See [bootstrap registrars](../architecture/bootstrap-registrars.md) and [provider/factory DI](../architecture/dependency-injection.md).

The crate DAG is not a C4 deployment view. It shows one contract core (`forge-core`, one module per contract), one optional hosted system package, one independent template renderer, a local application/terminal pair, and the remote/agent/IDE capability crates. `forge-template` imports bootstrap/provider unconditionally for its public assembly API and has no incoming runtime edge from the local app. Its opt-in `cli` feature selects Task, description, I/O, bridge and ingress contracts; the default library tree omits those optional edges. Example/test imports remain dev dependencies. The standalone public-consumer fixture is a test package, not an additional shipped application, and is omitted from this workspace DAG. Dashed edges are actual optional Cargo dependencies: the IDE codec and the remote contract. Core never imports these implementations. The dependency guard checks the manifests and the consumer normal-dependency trees; dev-only test edges are omitted from this diagram. The internal envelope/bridge is generic over a capability-owned payload enum. The local application owns its command sum and implements `Payload`. In another application, direct `Bridge<CapabilityPayload>` use requires that enum's owning crate to import/implement the narrow ingress contract; an application cannot implement a foreign trait for another crate's enum. The header selects the registered route; variant mismatch is rejected before effects. Optional wire codecs live outside this typed path. The sequence depicts a successful new-key durable submission; rejection, replay, and failure semantics are described in the [blueprint](../architecture/forge-framework-blueprint.md).

Diagram07 is a component/phase planning view, not deployed infrastructure or a package dependency graph. It shows the implemented local node/terminal and typed core/native disk pieces plus explicitly stepped local jobs, while the remote boundary remains proposed. Follow the [kernel plan](../architecture/forge-system-plan.md) for gates and the distinction between hosted services and a real OS kernel. No remote transport is selected.

Regenerate from the repository root with Graphviz installed:

```bash
for source in docs/diagrams/*.dot; do
  dot -Tsvg "$source" -o "${source%.dot}.svg"
done
```

Review the rendered images after changing source; successful rendering alone does not establish readable labels, correct boundaries, or sensible dependency direction. PNG previews can be rendered locally with `dot -Tpng` for visual QA; they need not be committed alongside the scalable SVGs.

## Forge IDE first capability

[M11 Mermaid source](mermaid/m11-ide-inspection.mmd) and
[rendered SVG](mermaid/images/m11-ide-inspection.svg) show the implemented public
registrar/factory/provider, admitted task, rooted native I/O, real syntax parser
and YAML boundary. DOT04 includes its actual Forge imports; external parser,
capability-filesystem and optional YAML libraries remain inside this capability.
[Usage and precise scope](../../src/rust/forge-ide/README.md).

## Implemented remote node-info slice

[Mermaid M12](mermaid/m12-remote-node-info.mmd) · [SVG](mermaid/images/m12-remote-node-info.svg) · [Design and limits](../architecture/remote-node-info.md). This is a mutual-TLS loopback proof, not a deployed agent or the full proposed remote execution model.

- [Implemented configured remote IDE agent: M18](mermaid/README.md#m18--implemented-configured-remote-ide-agent) — actual localhost-tested composition and shared entry.

## Forge IDE UI proposal

[Design report](../proposals/forge-ide-ui.md) · [earlier PDF snapshot](../proposals/forge-ide-ui.pdf) · [Captions and sources](mermaid/README.md#forge-ide-ui-proposal). M19–M24 add proposed package, build/runtime, sequence, state, trust and typed-interface views; they do not replace the implemented agent M18 or historical remote proposal.

| Proposed UI view | Source | Image |
| --- | --- | --- |
| M19 Package imports | [Mermaid](mermaid/m19-ui-layout.mmd) | [SVG](mermaid/images/m19-ui-layout.svg) |
| M20 Build versus runtime | [Mermaid](mermaid/m20-ui-build-runtime.mmd) | [SVG](mermaid/images/m20-ui-build-runtime.svg) |
| M21 Admitted request | [Mermaid](mermaid/m21-ui-request.mmd) | [SVG](mermaid/images/m21-ui-request.svg) |
| M22 UI lifecycle | [Mermaid](mermaid/m22-ui-state.mmd) | [SVG](mermaid/images/m22-ui-state.svg) |
| M23 Trust boundaries | [Mermaid](mermaid/m23-ui-trust.mmd) | [SVG](mermaid/images/m23-ui-trust.svg) |
| M24 Typed interface sketch | [Mermaid](mermaid/m24-ui-contracts.mmd) | [SVG](mermaid/images/m24-ui-contracts.svg) |

<!-- catalog:start -->
## Catalog

Every file in this section:

- [01-context.dot](01-context.dot)
- [01-context.svg](01-context.svg)
- [02-containers.dot](02-containers.dot)
- [02-containers.svg](02-containers.svg)
- [03-components.dot](03-components.dot)
- [03-components.svg](03-components.svg)
- [04-package-dependencies.dot](04-package-dependencies.dot)
- [04-package-dependencies.svg](04-package-dependencies.svg)
- [05-submit-sequence.dot](05-submit-sequence.dot)
- [05-submit-sequence.svg](05-submit-sequence.svg)
- [06-provider-assembly.dot](06-provider-assembly.dot)
- [06-provider-assembly.svg](06-provider-assembly.svg)
- [07-hosted-system-plan.dot](07-hosted-system-plan.dot)
- [07-hosted-system-plan.svg](07-hosted-system-plan.svg)
- [mermaid/README.md](mermaid/README.md)
- [mermaid/agent-usage-collection.mmd](mermaid/agent-usage-collection.mmd)
- [mermaid/agent-usage-providers.mmd](mermaid/agent-usage-providers.mmd)
- [mermaid/coding-agent-completion.mmd](mermaid/coding-agent-completion.mmd)
- [mermaid/coding-agent-lifecycle.mmd](mermaid/coding-agent-lifecycle.mmd)
- [mermaid/coding-agent-ownership.mmd](mermaid/coding-agent-ownership.mmd)
- [mermaid/coding-agent-takeover.mmd](mermaid/coding-agent-takeover.mmd)
- [mermaid/content-identity-components.mmd](mermaid/content-identity-components.mmd)
- [mermaid/content-identity-data.mmd](mermaid/content-identity-data.mmd)
- [mermaid/content-identity-external.mmd](mermaid/content-identity-external.mmd)
- [mermaid/content-identity-native.mmd](mermaid/content-identity-native.mmd)
- [mermaid/forge-game-worker-handoff.mmd](mermaid/forge-game-worker-handoff.mmd)
- [mermaid/forge-studio-worker-lease.mmd](mermaid/forge-studio-worker-lease.mmd)
- [mermaid/forge-worker-ownership.mmd](mermaid/forge-worker-ownership.mmd)
- [mermaid/game-asset-pipeline-contract.mmd](mermaid/game-asset-pipeline-contract.mmd)
- [mermaid/game-asset-pipeline-cook.mmd](mermaid/game-asset-pipeline-cook.mmd)
- [mermaid/game-asset-pipeline-load.mmd](mermaid/game-asset-pipeline-load.mmd)
- [mermaid/game-physics-animation.mmd](mermaid/game-physics-animation.mmd)
- [mermaid/game-physics-authority.mmd](mermaid/game-physics-authority.mmd)
- [mermaid/game-physics-tick.mmd](mermaid/game-physics-tick.mmd)
- [mermaid/images/agent-usage-collection.svg](mermaid/images/agent-usage-collection.svg)
- [mermaid/images/agent-usage-providers.svg](mermaid/images/agent-usage-providers.svg)
- [mermaid/images/coding-agent-completion.svg](mermaid/images/coding-agent-completion.svg)
- [mermaid/images/coding-agent-lifecycle.svg](mermaid/images/coding-agent-lifecycle.svg)
- [mermaid/images/coding-agent-ownership.svg](mermaid/images/coding-agent-ownership.svg)
- [mermaid/images/coding-agent-takeover.svg](mermaid/images/coding-agent-takeover.svg)
- [mermaid/images/content-identity-components.svg](mermaid/images/content-identity-components.svg)
- [mermaid/images/content-identity-data.svg](mermaid/images/content-identity-data.svg)
- [mermaid/images/content-identity-external.svg](mermaid/images/content-identity-external.svg)
- [mermaid/images/content-identity-native.svg](mermaid/images/content-identity-native.svg)
- [mermaid/images/forge-game-worker-handoff.svg](mermaid/images/forge-game-worker-handoff.svg)
- [mermaid/images/forge-studio-worker-lease.svg](mermaid/images/forge-studio-worker-lease.svg)
- [mermaid/images/forge-worker-ownership.svg](mermaid/images/forge-worker-ownership.svg)
- [mermaid/images/game-asset-pipeline-contract.svg](mermaid/images/game-asset-pipeline-contract.svg)
- [mermaid/images/game-asset-pipeline-cook.svg](mermaid/images/game-asset-pipeline-cook.svg)
- [mermaid/images/game-asset-pipeline-load.svg](mermaid/images/game-asset-pipeline-load.svg)
- [mermaid/images/game-physics-animation.svg](mermaid/images/game-physics-animation.svg)
- [mermaid/images/game-physics-authority.svg](mermaid/images/game-physics-authority.svg)
- [mermaid/images/game-physics-tick.svg](mermaid/images/game-physics-tick.svg)
- [mermaid/images/m01-contracts.svg](mermaid/images/m01-contracts.svg)
- [mermaid/images/m02-bootstrap.svg](mermaid/images/m02-bootstrap.svg)
- [mermaid/images/m03-disk-request.svg](mermaid/images/m03-disk-request.svg)
- [mermaid/images/m04-system-phases.svg](mermaid/images/m04-system-phases.svg)
- [mermaid/images/m05-foundation-modules.svg](mermaid/images/m05-foundation-modules.svg)
- [mermaid/images/m06-foundation-interfaces.svg](mermaid/images/m06-foundation-interfaces.svg)
- [mermaid/images/m07-job-lifecycle.svg](mermaid/images/m07-job-lifecycle.svg)
- [mermaid/images/m08-remote-admission.svg](mermaid/images/m08-remote-admission.svg)
- [mermaid/images/m09-template-architecture.svg](mermaid/images/m09-template-architecture.svg)
- [mermaid/images/m10-template-render.svg](mermaid/images/m10-template-render.svg)
- [mermaid/images/m11-ide-inspection.svg](mermaid/images/m11-ide-inspection.svg)
- [mermaid/images/m12-remote-node-info.svg](mermaid/images/m12-remote-node-info.svg)
- [mermaid/images/m13-remote-ide-context.svg](mermaid/images/m13-remote-ide-context.svg)
- [mermaid/images/m14-remote-ide-components.svg](mermaid/images/m14-remote-ide-components.svg)
- [mermaid/images/m15-remote-ide-contracts.svg](mermaid/images/m15-remote-ide-contracts.svg)
- [mermaid/images/m16-remote-ide-request.svg](mermaid/images/m16-remote-ide-request.svg)
- [mermaid/images/m17-remote-ide-bootstrap.svg](mermaid/images/m17-remote-ide-bootstrap.svg)
- [mermaid/images/m18-agent-implementation.svg](mermaid/images/m18-agent-implementation.svg)
- [mermaid/images/m19-ui-layout.svg](mermaid/images/m19-ui-layout.svg)
- [mermaid/images/m20-ui-build-runtime.svg](mermaid/images/m20-ui-build-runtime.svg)
- [mermaid/images/m21-ui-request.svg](mermaid/images/m21-ui-request.svg)
- [mermaid/images/m22-ui-state.svg](mermaid/images/m22-ui-state.svg)
- [mermaid/images/m23-ui-trust.svg](mermaid/images/m23-ui-trust.svg)
- [mermaid/images/m24-ui-contracts.svg](mermaid/images/m24-ui-contracts.svg)
- [mermaid/images/m25-ui-implementation.svg](mermaid/images/m25-ui-implementation.svg)
- [mermaid/images/m26-ui-components.svg](mermaid/images/m26-ui-components.svg)
- [mermaid/images/m27-ui-navigation.svg](mermaid/images/m27-ui-navigation.svg)
- [mermaid/images/m28-ui-transitions.svg](mermaid/images/m28-ui-transitions.svg)
- [mermaid/images/m29-ui-docs-handoff.svg](mermaid/images/m29-ui-docs-handoff.svg)
- [mermaid/m01-contracts.mmd](mermaid/m01-contracts.mmd)
- [mermaid/m02-bootstrap.mmd](mermaid/m02-bootstrap.mmd)
- [mermaid/m03-disk-request.mmd](mermaid/m03-disk-request.mmd)
- [mermaid/m04-system-phases.mmd](mermaid/m04-system-phases.mmd)
- [mermaid/m05-foundation-modules.mmd](mermaid/m05-foundation-modules.mmd)
- [mermaid/m06-foundation-interfaces.mmd](mermaid/m06-foundation-interfaces.mmd)
- [mermaid/m07-job-lifecycle.mmd](mermaid/m07-job-lifecycle.mmd)
- [mermaid/m08-remote-admission.mmd](mermaid/m08-remote-admission.mmd)
- [mermaid/m09-template-architecture.mmd](mermaid/m09-template-architecture.mmd)
- [mermaid/m10-template-render.mmd](mermaid/m10-template-render.mmd)
- [mermaid/m11-ide-inspection.mmd](mermaid/m11-ide-inspection.mmd)
- [mermaid/m12-remote-node-info.mmd](mermaid/m12-remote-node-info.mmd)
- [mermaid/m13-remote-ide-context.mmd](mermaid/m13-remote-ide-context.mmd)
- [mermaid/m14-remote-ide-components.mmd](mermaid/m14-remote-ide-components.mmd)
- [mermaid/m15-remote-ide-contracts.mmd](mermaid/m15-remote-ide-contracts.mmd)
- [mermaid/m16-remote-ide-request.mmd](mermaid/m16-remote-ide-request.mmd)
- [mermaid/m17-remote-ide-bootstrap.mmd](mermaid/m17-remote-ide-bootstrap.mmd)
- [mermaid/m18-agent-implementation.mmd](mermaid/m18-agent-implementation.mmd)
- [mermaid/m19-ui-layout.mmd](mermaid/m19-ui-layout.mmd)
- [mermaid/m20-ui-build-runtime.mmd](mermaid/m20-ui-build-runtime.mmd)
- [mermaid/m21-ui-request.mmd](mermaid/m21-ui-request.mmd)
- [mermaid/m22-ui-state.mmd](mermaid/m22-ui-state.mmd)
- [mermaid/m23-ui-trust.mmd](mermaid/m23-ui-trust.mmd)
- [mermaid/m24-ui-contracts.mmd](mermaid/m24-ui-contracts.mmd)
- [mermaid/m25-ui-implementation.mmd](mermaid/m25-ui-implementation.mmd)
- [mermaid/m26-ui-components.mmd](mermaid/m26-ui-components.mmd)
- [mermaid/m27-ui-navigation.mmd](mermaid/m27-ui-navigation.mmd)
- [mermaid/m28-ui-transitions.mmd](mermaid/m28-ui-transitions.mmd)
- [mermaid/m29-ui-docs-handoff.mmd](mermaid/m29-ui-docs-handoff.mmd)
- [mermaid/mermaid-config.json](mermaid/mermaid-config.json)
- [mermaid/package-lock.json](mermaid/package-lock.json)
- [mermaid/package.json](mermaid/package.json)
- [mermaid/render-manifest.json](mermaid/render-manifest.json)
- [mermaid/validate.mjs](mermaid/validate.mjs)
- [mission-control-sagas/01-mission-control.mmd](mission-control-sagas/01-mission-control.mmd)
- [mission-control-sagas/02-mcp-task-saga.mmd](mission-control-sagas/02-mcp-task-saga.mmd)
- [mission-control-sagas/03-workspace-sync.mmd](mission-control-sagas/03-workspace-sync.mmd)
- [mission-control-sagas/04-main-release.mmd](mission-control-sagas/04-main-release.mmd)
- [mission-control-sagas/05-artifact-distribution.mmd](mission-control-sagas/05-artifact-distribution.mmd)
- [mission-control-sagas/06-current-artifact-path.mmd](mission-control-sagas/06-current-artifact-path.mmd)
<!-- catalog:end -->
