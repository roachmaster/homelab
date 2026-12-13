# Homelab

Forge combines a small Rust application-assembly framework with a concrete software-delivery system: an Agents portal, isolated coding workers, independent review, native CI verification and trusted publication. Workbench, game/runtime and Studio capabilities are additional consumers of the same explicit contracts.

## Current implementation

The [current implementation overview](docs/design/implementation-status.md)
maps the Portal, workers, CI and delivery services to their Rust workspaces.
Portal navigation exposes Agents, Workbench, Home and Design. The design references
retain historical Chat and Mail documentation.

## Mission Control K3s component DAG

[![Mission Control DAG showing components and Kubernetes resources as nodes](docs/diagrams/mission-control-k3s/dag.svg)](docs/diagrams/mission-control-k3s/dag.svg)

Arrows point from each consumer to the service or storage resource it uses.
Node status comes from the dated [cluster report](docs/diagrams/mission-control-k3s/report.json).
See the [namespace component view](docs/diagrams/mission-control-k3s/components.svg)
for a grouped view of request paths, event flow, and PVC totals. The
[Forge Portal zoom](docs/diagrams/mission-control-k3s/portal.svg) isolates the
browser, Portal, and source agent path.

## Test strategies

![Live Forge Portal beside the component test. The browser becomes a driver that invokes the Portal controller directly, and the source agent becomes a harness of in-memory IoClient fixtures.](docs/diagrams/mission-control-k3s/forge-portal-live-and-test.svg)

### Feature approval for main

A feature has exactly two approval criteria for merging into `main`: a passing
**unit test run** and a passing **in-memory component test report**. The trusted
verifier binds both reports to the exact candidate tree at the current PR head.
Required static guards run inside the prescribed Stage 1 suites. Cross-crate
integration, release candidate smoke, and live browser QA apply at later
transitions. [Two-Evidence Merge Law](AGENTS.md#stage-1-feature-approval)

### In-memory component tests

A component test exercises the real component as a black box. The **Forge Portal
Driver** invokes the exposed controller or entry point directly with typed input.
The **Forge Portal Harness** supplies injected implementations of the component’s
outbound `IoClient` contracts. It returns seeded values or errors and records
outgoing requests and events. Both boundaries run inside the test process,
eliminating HTTP servers, network calls, and live dependencies from the fixture.

Assert what goes in and what comes out. Check the typed response or error and
the effects visible at the outbound ports. For work that crosses a thread or
task boundary, capture the observable requests, events, or completion through
the harness and assert ordering or counts when the contract requires them.
Keep assertions on public behavior so the component’s internals can be refactored
without rewriting the scenarios.

**Unit tests** cover individual rules and edge cases. **Component tests** show
how those rules work together through the component’s public API. Together they
verify that the component behaves as intended. Integration suites cover HTTP
serialization, network transport, and live dependency wiring at their own
boundaries. [Four-stage SDLC](AGENTS.md#2-four-stage-sdlc)

### Black-box BDD

Use Given to set up a reachable state and configure the harness, When to invoke
one public operation through the driver, and Then to assert the result and the
outbound effects. For example, seed the report the source agent would return
and test the Portal inspection contract with a direct call.

```gherkin
Scenario: Inspect an authorized workspace
  Given the Portal can inspect a workspace with a seeded project report
  When the driver submits a typed inspection request
  Then the caller receives the report and the harness records one outbound call
```

For the denied case, seed a workspace outside the caller’s grant, submit the
same kind of request, and assert a typed denial and zero inspection calls.
Bind scenarios with `forge_scene::bdd` and inject the fixtures when assembling
the real component. [Write Forge BDD tests](.agents/skills/write-forge-bdd-tests/SKILL.md) ·
[Pinpoint scenarios](.agents/skills/pinpoint-scenarios/SKILL.md)

### Forge Source Agent component tests

![The Source Agent Driver invokes the real agent directly. The Source Agent Harness provides a virtual disk and records filesystem requests.](docs/diagrams/mission-control-k3s/source-agent-component-test.svg)

The Source Agent test design calls for black-box BDD scenarios. The **Forge Source Agent
Driver** submits a typed inspection or source-read request to the agent’s entry
point. The **Forge Source Agent Harness** implements the filesystem `IoClient`
as an in-memory virtual disk. It seeds directory entries and file bytes, returns
typed filesystem errors, and records operations such as `FsRequest::Read`.
The real agent handles project admission and calls the production source task.
[Source read contract](src/rust/ide/forge-ide/src/task/source.rs)

Example scenarios for the source-read boundary:

| Given | When | Then |
| --- | --- | --- |
| The agent can read an authorized project file whose seeded bytes match the inspected digest. | The driver requests the selected file. | The driver receives the expected text and digest. The harness records the requested path and read limit. |
| The agent can read a project file whose bytes have changed since inspection. | The driver requests it with the earlier digest. | The agent returns a typed error and withholds the source document. |
| The agent can enforce the caller’s project grant. | The driver requests a file from a project outside that grant. | The agent denies the request and the harness records zero disk operations. |

### Executable component features

- [Portal inspection and source reads](src/rust/authoring/forge-scene/features/forge_portal_source_component.feature) drives the production typed controller in process. It covers project and session admission, report projection, report-bound file selection, digest verification, and unavailable source.
- [Source agent over a virtual disk](src/rust/authoring/forge-scene/features/forge_source_agent_component.feature) drives the production dispatcher and project tasks with an injected filesystem `IoClient`. It covers project grants, inspection, matching and changed source, invalid selections, expiry, missing files, read bounds, and binary content.

Run the component tests from the repository root:

```sh
cargo test --manifest-path src/rust/applications/Cargo.toml --offline --locked \
  -p forge-portal-web --features host --lib portal_inspection_and_source_component_scenarios
cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked \
  -p forge-agent --lib source_agent_component_scenarios_over_virtual_disk
```

The [Portal-to-agent mTLS feature](src/rust/authoring/forge-scene/features/forge_edge_portal_source_inspection.feature)
exercises the transport boundary in its integration fixture.

## Mission Control K3s workload snapshot

[![Mission Control K3s workload diagram by namespace](docs/diagrams/mission-control-k3s/workloads.svg)](docs/diagrams/mission-control-k3s/workloads.svg)

The diagram shows deployment readiness and pod phases across all namespaces
at the capture time printed in the image. View the
[resource report](docs/diagrams/mission-control-k3s/report.json) or
[render and refresh it from the Mac](docs/diagrams/mission-control-k3s/README.md).

## Forge framework portfolio

Start Forge capability and adapter work with [Wire Forge Providers](.agents/skills/wire-forge-providers/SKILL.md).

- [Documentation index](docs/README.md): observed repository findings versus proposed architecture.
- [16 repository reviews](docs/reviews/README.md): reusable ideas, risks, and boundaries.
- [Framework blueprint and assembly model](docs/architecture/forge-framework-blueprint.md).
- [C4 and supporting diagrams](docs/diagrams/README.md).
- [Forge IDE UI proposal](docs/proposals/forge-ide-ui.md) · [earlier PDF snapshot](docs/proposals/forge-ide-ui.pdf) · [six Mermaid/SVG views](docs/diagrams/mermaid/README.md#forge-ide-ui-proposal) — original proposal, now followed by the [generated inspection UI](src/rust/applications/forge-portal-web/README.md).
- [Remote Forge IDE: implementation and original proposal](docs/proposals/remote-ide.md) · [visual PDF](docs/proposals/remote-ide-proposal.pdf) · [five Mermaid/SVG views](docs/diagrams/mermaid/README.md#remote-ide-proposal).
- [Detailed future jobs, access and remote interfaces](docs/architecture/foundation-interfaces.md) — proposed modules, typed contracts and ownership/state diagrams.
- [Implementation roadmap](docs/roadmap/forge-framework.md).
- [Hosted system research and phased plan](docs/architecture/forge-system-plan.md): implemented local node/status and bounded jobs, plus a narrow authenticated network proof; remote deployment remains future.

The [first Rust core](src/rust/README.md) now implements typed contracts, a synchronous shared bridge, factory/provider/lease primitives, independent I/O-client/task contracts, and atomic typed bootstrap registration with runnable optional-package consumers and focused tests. Optional [`forge-clients` disk and node modules](src/rust/kernel/forge-clients/README.md) add native filesystem inspection, client-local navigation and local node observation without shell commands. They are hosted system clients, not a bootable OS. Broader federation and framework automation remain proposals; authenticated durable jobs and managed writes now have separate concrete implementations; earlier repository reviews are not fresh build/test certifications.

## Forge GPU inference

The [Mission Control runner](src/resources/deploy/mission-control/agent-runner/README.md) retains native Chat/Mail APIs, PostgreSQL history and queued inference contracts. The current portal sends no Chat/Mail inference requests. See the dated [service inventory](docs/architecture/forge-ide-system-inventory.yaml) for earlier GPU endpoints; the Web-only deployment does not requalify GPU/model availability.

## Forge IDE read-only workbench

[![Current generated Workbench fixture](src/rust/applications/forge-portal-web/design/forge-ide-workbench-desktop.png)](docs/design/forge-ide-wireframes/README.md)

The [generated workbench](src/rust/applications/forge-portal-web/WORKBENCH.md) opens a single allowed project automatically and provides project-wide file/symbol search, Explorer, Outline and a read-only source viewer. Opening a file reads bounded source through the admitted host and agent; its SHA-256 must match the bytes used for inspection. Selecting a symbol reveals its numbered source lines, including on phones. Problems, metadata and source-shape analysis remain supporting tools. The [original wireframes](docs/design/forge-ide-wireframes/README.md) above are design images, not screenshots. Managed editing/saving are implemented behind explicit project opt-in and revision checks; LSP and general Run/Debug remain future capabilities.

[Component, page and transition contracts](docs/design/forge-ide-components/README.md) describe current compositions and state ownership, including the mobile controls. The [generated IDE](src/rust/applications/forge-portal-web/README.md) opens to Agents; the consolidated source uses local WASM ABI19. Deploy matching host and HTML/CSS/JS/WASM assets atomically. The native gateway admits `ide.source` separately and validates inspected-content digests; an unchanged agent can remain running only after its wire compatibility is verified. Native/WASM checks and real-browser desktop/narrow acceptance remain distinct gates.

## Forge IDE generated browser boundary

[![Generated UI build and runtime ownership](docs/diagrams/mermaid/images/m25-ui-implementation.svg)](src/rust/applications/forge-portal-web/README.md)

The [earlier UI report snapshot](docs/proposals/forge-ide-ui.pdf) uses Mission Control as a guide, not a source of truth: Rust-owned state, thin worker/DOM adapters, and an explicitly secured host bridge to the existing agent. The [new implementation](src/rust/applications/forge-portal-web/README.md) adds a generated inspection UI and loopback-bound host. Explicit HTTPS-origin configuration supports an access-controlled proxy with Secure cookies and optional automatic sessions using the proxy's existing sign-in; see [deployment and rollback](src/rust/applications/forge-portal-web/deploy/README.md). It remains single-operator; source is read-only by default and managed writes require explicit opt-in. The [current UI skill](.agents/skills/design-forge-ui/SKILL.md) and [updated proposal](docs/proposals/forge-ide-ui.md) supersede its manual-asset authoring advice: application HTML/CSS/JS must be generated from declarations.

## Run the local Forge system

The optional [Jenkins I/O client](src/rust/ci/forge-ci-common/README.md) plugs into the
existing terminal with `FEATURES=jenkins` and explicit `--jenkins-config` startup
selection. Its [architecture reference](docs/architecture/forge-ci-common.md)
describes factory/provider assembly, token authentication and command admission.

From the repository root with stable Rust, GNU Make and Python 3.9+. UI generation/CI also requires Node20+ and the `wasm32-unknown-unknown` Rust target:

```bash
make fetch-locked # once for dependencies
make                         # discover the available targets
make run ARGS='node.info'
make run ARGS='disk.list --help' # typed command arguments and defaults
make session                 # local stateful terminal
make run ARGS='jobs.submit --help' # bounded local counter
make run NO_DEFAULT_FEATURES=1 ARGS='node.status'
make test                    # workspace tests
make ci                      # native + actual WASM/generation gates
make ui-build                # generated assets; requires WASM target + Node
make ui ARGS='--help'         # configured loopback IDE web host
make ui-qa                   # build + sandboxed headless Chrome QA and reports
make asm                     # release assembly for the system library
```

The [root Makefile](Makefile) wraps Cargo in `src/rust/`; [target/feature selection,
assembly output and CI details](src/rust/README.md#root-makefile) include the direct
Cargo equivalents. These Make targets run checks; they do not publish source or
deploy services. The separately configured [Jenkins delivery workflow](docs/architecture/ci-pipeline.md)
owns trusted verification/publication. GitHub Actions remain disabled. New CI
profiles and this documentation require explicit qualification and rollout.

[Headless IDE QA](src/rust/applications/forge-portal-web/tests/browser/README.md) reuses the 28-group
real-browser workbench suite with stable scenario IDs, JSON/Markdown/JUnit results,
sanitized screenshots and independent cleanup reporting. Install its documented
browser prerequisites first; `make ui-qa` does not install or weaken browser security.
Native/unit checks and injected faults remain distinct from actual browser-to-agent
acceptance. Each run gets fresh ignored output rather than reusing stale evidence.

The terminal discovers its selected registered commands and sends typed requests through the shared bridge. The [`forge_core::command` contract](src/rust/kernel/forge-core/src/command/mod.rs) supplies names, help, named argument types and required/optional/default declarations; [`forge_core::task`](src/rust/kernel/forge-core/src/task/mod.rs) remains an independent execution stereotype. `help COMMAND` or `COMMAND --help` describes an admitted catalog entry without running the business task/client. In a session, use `disk.pwd`, `disk.list`, `disk.cd PATH`, `disk.permissions PATH`, `node.info`, `node.status`, `help`, then `exit`. Directory changes persist only in that session, not the process or your parent shell. Paths in session input are literal remaining text—not shell quoting or expansion. [Usage, feature selection and exit codes](src/rust/interfaces/forge-local/TERMINAL.md) · [Application assembly](src/rust/interfaces/forge-local/README.md).

**Implemented:** local node observations, command discovery, optional native disk navigation and [bounded local counter jobs](src/rust/interfaces/forge-local/JOBS.md). In one session use `jobs.submit KEY TOTAL`, copy its ID, then `jobs.inspect ID`, `jobs.step ID`, `jobs.cancel ID` and `jobs.list`. Only explicit stepping runs work; receipts are volatile and local owner labels are not authentication. Node status reports client-instance uptime/responding, not machine health. **Separate implemented slice:** authenticated durable jobs in `forge-jobs`. **Later:** generic remote execution and Raspberry Pi deployment.

## First authenticated network boundary

The optional [remote node-info slice](docs/architecture/remote-node-info.md) now
sends typed `node.info` through one `/forge/v1/dispatch` HTTPS gateway, with routing
metadata in HTTP headers, mutual TLS and separate destination
operation authorization, then the existing shared bridge. The original example remains a **loopback proof**. The separately configured
agent below adds read-only IDE inspection; no remote jobs or mutations are exposed.

```bash
make remote   # ephemeral in-memory demo identities; one read, then exit
```

HTTP/TLS/JSON and the private runtime stay outside core contracts. The client port,
task and typed results remain replaceable; gRPC or Bitwave is not required.
[Public adapter API and limits](src/rust/ide/forge-remote-https/README.md) ·
[Mermaid source](docs/diagrams/mermaid/m12-remote-node-info.mmd) ·
[SVG](docs/diagrams/mermaid/images/m12-remote-node-info.svg).

## Configured remote Forge IDE

[`forge-agent`](src/rust/authoring/forge-agent/README.md) now assembles node information and
read-only project inspection through the same mutual-TLS gateway. Select a named
remote node and an authorized project alias, never a caller-supplied remote path.
The task/report remain typed; YAML is the CLI output boundary.

```bash
make agent # help without credentials or network I/O
make agent ARGS='serve --config /path/to/server.json'
make agent ARGS='node.info --config /path/to/client.json --node lab'
make agent ARGS='inspect --config /path/to/client.json --node lab --project workspace'
```

![Implemented configured agent layout](docs/diagrams/mermaid/images/m18-agent-implementation.svg)

[Configuration, security boundaries and limits](src/rust/authoring/forge-agent/README.md) ·
[Original visual proposal PDF](docs/proposals/remote-ide-proposal.pdf) ·
[Milestone status](docs/proposals/remote-ide.md) ·
[Mermaid source](docs/diagrams/mermaid/m18-agent-implementation.mmd).
Two real processes are tested on localhost with ephemeral credentials. The [service inventory](docs/architecture/forge-ide-system-inventory.yaml) records the separately configured operating setup. The original localhost proof does not qualify production credential rotation or broader remote execution.

## Optional template rendering

[`forge-template`](src/rust/kernel/forge-template/README.md) is a schema-checked,
bounded Mustache-like renderer with method chains and 38 builtins, plus an opt-in
[single-shot template CLI](src/rust/kernel/forge-template/CLI.md). It is not a project
generator or a command added to the separate Forge terminal.
Default builtins are pure; custom methods are explicit trusted callbacks.
It accepts capability-local typed values, returns a complete string or typed error,
and exposes reusable `forge_template::assembly` config/factory/registrar APIs.
Only bootstrap/provider contracts are unconditional dependencies; the render algorithm
remains pure. Its example consumes those exports, then adds application-owned
task/description/bridge wiring without forcing I/O or transport:

```bash
make test PACKAGE=forge-template
make template ARGS='render --template "Hello, {{name.to_uppercase()}}!" --text name=Forge'
cargo run --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-template --example registered_render
```

### Template architecture and render flow

These Mermaid views cover the optional renderer library and its development
example. The separate opt-in CLI now consumes the same public assembly API; its
[execution and ownership flow](src/rust/kernel/forge-template/CLI.md#execution-and-ownership)
is documented alongside usage.

![Implemented optional template renderer architecture](docs/diagrams/mermaid/images/m09-template-architecture.svg)

- [Architecture SVG](docs/diagrams/mermaid/images/m09-template-architecture.svg) · [Mermaid source](docs/diagrams/mermaid/m09-template-architecture.mmd)
- [Method-enabled render sequence SVG](docs/diagrams/mermaid/images/m10-template-render.svg) · [Mermaid source](docs/diagrams/mermaid/m10-template-render.mmd)
- [Detailed captions](docs/diagrams/mermaid/README.md#implemented-template-renderer) distinguish library behavior, trusted callbacks and example-only composition.

## Forge IDE — project inspection

The first [Forge IDE capability](src/rust/ide/forge-ide/README.md) emits a read-only
project tree and Rust AST-derived declaration hierarchy as YAML. Traits, impls,
methods, types, modules, spans and line counts are inspected with a real parser;
this is not type checking or a full expression AST.

```bash
make fetch-locked # first dependency setup
make ide ARGS='inspect src/rust/kernel/forge-core'
```

![Implemented Forge IDE inspection flow](docs/diagrams/mermaid/images/m11-ide-inspection.svg)

[Mermaid source](docs/diagrams/mermaid/m11-ide-inspection.mmd) ·
[Scope, output, limits and public integration](src/rust/ide/forge-ide/README.md).

## Framework diagrams

**Implemented contracts**, shown as UML-like Mermaid (Rust type parameters and lifetimes are explained in the captions):

![Implemented Forge contracts and disk examples](docs/diagrams/mermaid/images/m01-contracts.svg)

- [Contracts: SVG](docs/diagrams/mermaid/images/m01-contracts.svg) · [Mermaid source](docs/diagrams/mermaid/m01-contracts.mmd)
- [Bootstrap sequence: SVG](docs/diagrams/mermaid/images/m02-bootstrap.svg) · [Mermaid source](docs/diagrams/mermaid/m02-bootstrap.mmd)
- [Typed disk request: SVG](docs/diagrams/mermaid/images/m03-disk-request.svg) · [Mermaid source](docs/diagrams/mermaid/m03-disk-request.mmd)
- [Local checkpoint and planned phases: SVG](docs/diagrams/mermaid/images/m04-system-phases.svg) · [Mermaid source](docs/diagrams/mermaid/m04-system-phases.mmd)

The **broader foundation** has a proposed module/interface set, with the narrow local counter lifecycle now implemented:

- [Module boundaries](docs/diagrams/mermaid/images/m05-foundation-modules.svg) · [Typed ports](docs/diagrams/mermaid/images/m06-foundation-interfaces.svg)
- [Job lifecycle](docs/diagrams/mermaid/images/m07-job-lifecycle.svg) · [Remote admission sequence](docs/diagrams/mermaid/images/m08-remote-admission.svg)
- [Design and stability decisions](docs/architecture/foundation-interfaces.md) · [Rust interface sketches](docs/architecture/foundation-contracts.md)

M07 describes the implemented local counter lifecycle. The generic module/interface model and remote/authentication flows remain design artifacts, not completed services.

[Diagram captions and reproducible local rendering](docs/diagrams/mermaid/README.md) distinguish implemented code from the [system plan](docs/architecture/forge-system-plan.md). No remote transport or bootable OS is implemented by these diagrams.

## Source sets

- [Source-set guide](src/README.md): boundaries, supporting files, and how to add a tool.
- [Rust](src/rust/README.md): capability crates and internal modules.
- [Python](src/python/README.md): purpose-oriented projects and import packages.
- [Bash](src/bash/README.md): executable tools and reusable shell libraries.

## Skills

Repository skills live separately from application code in `.agents/skills/`.

### Start here for Forge plug-and-play

Use [Wire Forge Providers](.agents/skills/wire-forge-providers/SKILL.md) first
when adding, changing, or reviewing a Forge capability or runtime dependency.
It connects typed ports, factories, provider scopes, and startup wiring, with
working examples from the Agent, Portal, playtest I/O, and durable jobs.

`Use $wire-forge-providers to add this capability and prove that the normal host selects and injects its provider.`

### Explicit workflow skills

These three adapted workflow skills are **explicit-invocation-only** and local to
this repository; they are not installed globally. Each includes its upstream MIT
license and pinned reconstruction provenance.

- [Diagnose Bugs](.agents/skills/diagnosing-bugs/SKILL.md): build a symptom-specific reproduction, test causes and verify a scoped correction. Invoke `$diagnosing-bugs`.
- [Verify Before Completion](.agents/skills/verification-before-completion/SKILL.md): match final claims to current evidence and disclose unrun checks. Invoke `$verification-before-completion`.
- [Simplify Code](.agents/skills/code-simplification/SKILL.md): improve clarity without changing behavior, public integration or typed boundaries. Invoke `$code-simplification`.

### Forge design and implementation skills

- [Design Modern UI](.agents/skills/design-modern-ui/SKILL.md) establishes the action hierarchy, launcher and documentation treatments, dark surfaces, and responsive layout before UI declarations change.
- [Design Package Boundaries](.agents/skills/design-package-boundaries/SKILL.md): capability-first packages and practical hexagonal boundaries, without unnecessary layers.
- [Model Forge Modules](.agents/skills/model-forge-module/SKILL.md): explain the composition DSL and model a capability/module assembly.
- [Design Forge IDE UX](.agents/skills/design-forge-ide-ux/SKILL.md): design and review a task-oriented IDE, recognizable Explorer and dominant selected work area, with truthful capabilities and progressively disclosed analysis.
- [Design Forge UI](.agents/skills/design-forge-ui/SKILL.md): generate HTML/CSS/JS from YAML/Rust component declarations; separate main-thread presentation from worker/WASM logic.
- [Test Forge UI](.agents/skills/test-forge-ui/SKILL.md): reuse the existing real-browser QA harness, inspect rendered and keyboard behavior, and distinguish real-agent evidence from controlled probes.
- [Design Forge Front Door](.agents/skills/design-forge-front-door/SKILL.md): preserve one HTTP gateway and header-selected destinations, with current versus future method semantics.
- [Trace Forge Commands](.agents/skills/trace-forge-command/SKILL.md): follow typed header-directed admission, handlers and effects.
- [Expose Forge Capability](.agents/skills/expose-forge-capability/SKILL.md): deliver public config/factory/registrar exports with an independent consumer proof, not example-only integration.

The framework-specific skills share one [DSL semantic reference](docs/architecture/framework-dsl.md). Keep these repository-local skills with their linked documentation; the broader DSL is an evolving Rust-embedded composition model, not an implemented parser; the linked core documents its real public API subset.

The UI/UX skills also include focused workbench-craft and generated-motion
guidance adapted from VoltAgent's design reference index, design-taste,
Impeccable and Emil Kowalski, with optional already-configured Playwright MCP
exploration in the QA skill. [Pinned sources, changes and licenses](docs/design/skill-sources.md)
explain the adaptation to Forge's coding philosophy. No upstream suite, launcher,
hook, MCP server or dependency is installed by these repository-local skills.

See the [repository mantra](docs/MANTRA.md) for Forge's coding mottos.

Examples: `Use $model-forge-module to explain the DSL and model a notifications capability.`

`Use $design-forge-front-door to review a new destination or input adapter without adding per-task endpoints.`

`Use $trace-forge-command to trace this request and identify rejection before effects.`

`Use $design-package-boundaries to review this feature and propose cohesive packages, dependency rules, and a safe migration plan.`

The earlier Mail archive contract and migration0008 remain historical backend references. The current ABI13 portal has no Mail controls or mutation route, and legacy Mail links resolve to Agents. Reintroducing that UI requires an explicit request and fresh contract/rollout verification; an old archive flag does not enable it.
