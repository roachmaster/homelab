# Mermaid UML-like views

The gallery records implementation and design checkpoints. Read each view at
its stated scope. The [Rust workspace index](../../../src/rust/README.md)
owns current package and dependency information. For active Portal navigation
and verification stages, use the [implementation overview](../../design/implementation-status.md).


## Source content and verification identity

These source implementation views document explicitly selected `content-v2`
and preserved `legacy-v1` work. They do not claim live activation or a non-Git
CI/publication adapter. See the [identity reference](../../architecture/content-identity.md)
and [portal reader](https://portal.thedevex.com/design/content-identity).

| View | Editable source | Rendered diagram |
| --- | --- | --- |
| Immutable identity data | [Mermaid](content-identity-data.mmd) | [SVG](images/content-identity-data.svg) |
| Components and provider ownership | [Mermaid](content-identity-components.mmd) | [SVG](images/content-identity-components.svg) |
| Native review, freeze and resume | [Mermaid](content-identity-native.mmd) | [SVG](images/content-identity-native.svg) |
| External author and independent review | [Mermaid](content-identity-external.mmd) | [SVG](images/content-identity-external.svg) |

The data diagram uses actual immutable Python value types; composition arrows
describe owned entries and dashed dependencies bind content digests. Git
provenance remains outside these values. Components describe injected dependencies and
effect boundaries. Sequences distinguish a fresh snapshot from resume and retain
exact-candidate CI/merge authority after content equality is established.

## Framework and UI views

Editable Mermaid sources and committed SVGs for the framework checkpoints. **M01–M03 describe implemented synchronous code. M04 distinguishes the implemented local checkpoint from proposed later phases. M05/M06/M08 detail proposed future interfaces; M07 shows the implemented local counter lifecycle. M09/M10 describe the implemented optional template library and its development examples.** M11 shows implemented Forge IDE inspection. M12 shows the implemented HTTPS gateway; M13–M17 show the proposed two-machine IDE milestone. These complement, rather than replace, the existing [DOT/C4 architecture views](../README.md). M04 is a milestone view; DOT07 remains the hosted-system component planning view.

| View | Status and purpose | Source | Image |
| --- | --- | --- | --- |
| M01 — Contracts | Independent execution/description traits, ownership and native examples | [Mermaid](m01-contracts.mmd) | [SVG](images/m01-contracts.svg) |
| M02 — Bootstrap | Implemented disk singleton assembly, successful path | [Mermaid](m02-bootstrap.mmd) | [SVG](images/m02-bootstrap.svg) |
| M03 — Request | Implemented checked list-current path, with rejection gates | [Mermaid](m03-disk-request.mmd) | [SVG](images/m03-disk-request.svg) |
| M04 — System phases | Implemented local system/jobs versus proposed remote phases | [Mermaid](m04-system-phases.mmd) | [SVG](images/m04-system-phases.svg) |
| M09 — Template architecture | Implemented public integration and application-owned wiring | [Mermaid](m09-template-architecture.mmd) | [SVG](images/m09-template-architecture.svg) |
| M10 — Template rendering | Implemented validation, method chains and escaped output | [Mermaid](m10-template-render.mmd) | [SVG](images/m10-template-render.svg) |

## M01 — Implemented contracts

![Implemented Forge contracts and native disk examples](images/m01-contracts.svg)

UML-like notation abbreviates Rust, not a generated API reference. Dashed hollow-triangle arrows mean trait implementation; diamonds mean ownership; other labeled arrows show construction or use. Type parameters are omitted from class names for readability: the actual contracts include `Factory<T>` and `InstanceProvider<T>`, and the concrete containers are generic. `InstanceProvider::Lease<'a>` is a borrow-tied **GAT** promising `Deref`, not a dyn-compatible universal provider. `Singleton` owns one prebuilt value per provider and returns a borrow; `Transient` retains its factory and constructs an `OwnedLease` on each acquisition. Associated errors are preserved in `Result`.

`Task` and `IoClient` have independent normal dependency graphs. A pure task requires no client. `ListCurrentTask<C>` demonstrates constructor-injected client use, not a dependency of the Task contract on disk. The client accepts the task's prepared typed request. See the [actual Rust API](../../../src/rust/README.md), [provider contracts](https://github.com/roachmaster/homelab/blob/b95cbb046d1256e72546c691544b33336e38fb4f/src/rust/forge-provider/src/lib.rs) and [disk consumer](https://github.com/roachmaster/homelab/blob/d03f6d479c6ac29e4e4d3c050e34c3389ef7a79b/src/rust/examples/forge-bootstrap-demo/src/disk.rs).

`DescribeCommand` is independent of `Task`: `NodeTask<C>` implements both,
while discovery implements description without Task and the older list-current
Task need not expose metadata. Static per-operation descriptors own names/help
and semantic argument types/presence; they are not reflection over Rust input
fields. The terminal owns its help-option syntax and renders only the admitted
catalog. See [command descriptions](../../../src/rust/kernel/forge-core/README.md).

## M02 — Implemented bootstrap

![Implemented disk registrar, freeze and explicit singleton assembly](images/m02-bootstrap.svg)

This is the successful `DiskApplication` assembly path. The disk registrar is an ordinary package function returning a typed cohesive factory group, not a universal registrar trait. Registration validates configuration syntax without filesystem I/O. Consuming registry operations own metadata and typed tuples together; a conflict returns the unchanged original and incoming group. Freeze validates declared dependency availability/order; it is not an automatic graph executor or route-descriptor coverage checker. Factory creation is explicit after freeze; errors return no assembled application. The application itself wraps the singleton in `Rc`; the handle arrow is ownership shorthand, not a provider method returning `Rc`. The shown singleton path does not eagerly create transient instances. See [bootstrap contracts and limits](../../architecture/bootstrap-registrars.md).

## M03 — Implemented request

![Implemented list-current request, header admission gates, task and native client](images/m03-disk-request.svg)

The main arrows show **success**, with rejection points annotated rather than alternate executions drawn over the same path. Exact header destination/version lookup precedes admission, which precedes registered payload-kind consistency. Unknown route, denied policy or mismatched variant returns a typed error before calling the task/client. The task prepares `DiskRequest::List`; the injected handle acquires the singleton client; native filesystem inspection preserves paths and sorts entries. I/O errors propagate, not hidden retries. Header routing does not guess from payloads. The demo admission flag is not production authentication, and the current bridge is synchronous and not `Send`/`Sync`-shareable unchanged. A separate change-directory binding updates only client-local state after successful validation. See [typed ingress](../../architecture/framework-dsl.md) and [disk semantics](../../../src/rust/kernel/forge-clients/README.md).

## M04 — Local checkpoint and proposed system phases

![Existing core and disk foundation followed by proposed hosted system phases](images/m04-system-phases.svg)

The foundation, local node/discovery/terminal and explicitly stepped counter jobs are implemented. Teal marks existing code; amber marks proposed phases; gray marks host responsibilities or later gates. Later phase arrows show recommended delivery order, not runtime calls. The narrow M12 node-info proof selects optional mutual-TLS HTTPS on loopback; reachable remote deployment remains future. Jobs are not OS processes, and cancellation is cooperative. The host OS still supplies protected memory, processes and drivers. This is not a bootable kernel or a tested Raspberry Pi deployment. Follow the [researched kernel plan](../../architecture/forge-system-plan.md) for acceptance gates and open decisions.

## Proposed foundation interfaces

The [module design](../../architecture/foundation-interfaces.md) and [Rust contract sketches](../../architecture/foundation-contracts.md)
are the source of semantics for these four views. Broader module/port APIs remain **proposed**; the narrow M07 counter lifecycle is
now [implemented](../../../src/rust/interfaces/forge-local/JOBS.md). Proposed names are not
exported APIs and diagrams do not establish stability. Existing Task, description, I/O, provider and bridge contracts remain
independent and unchanged.

### M05 — Module and dependency boundaries

![Proposed foundation module boundaries](images/m05-foundation-modules.svg)

[Mermaid source](m05-foundation-modules.mmd). Amber nodes are logical units that may
start as private application modules; teal is the existing contract family.
Arrows are allowed **imports**, not calls, deployment units or registration order.
Access does not import jobs; concrete adapters depend inward on contracts. Crate
extraction requires an actual consumer boundary, not one package per class.

### M06 — Typed interface contracts

![Proposed typed foundation interfaces](images/m06-foundation-interfaces.svg)

[Mermaid source](m06-foundation-interfaces.mmd). “Proposed trait” marks new seams;
IoClient is existing. Rust associated types/lifetimes are abbreviated: each dyn
use fixes them; there are no generic dyn methods. The access-unit boundary owns
private principal issuance. JobService returns an owned bounded projection, not a
borrow escaping a RefCell guard. The owner pump releases engine borrows before
calling injected program code. Neither this diagram nor Arc makes today's bridge
concurrent; the provider GAT remains a separate non-universal-dyn contract.

### M07 — Job lifecycle and cancellation

![Implemented local counter lifecycle](images/m07-job-lifecycle.svg)

[Mermaid source](m07-job-lifecycle.mmd). Arrows show allowed state transitions; the [state table](../../architecture/foundation-interfaces.md#state-and-cancellation-rules) defines their triggers. Local owner labels are trusted input, not production authentication. This is a state-machine-style flowchart,
chosen from the renderer's supported Mermaid subset. “Running, cancel requested”
is a flag on Running, not confirmation of stopping. Queued expiry means never
started; a runtime overrun requests cooperative cancellation. Terminal states
never restart. Completion/failure can win the cancellation race. Retention and
uncertain remote outcomes are deliberately not execution states.

### M08 — Authenticated remote read sequence

![Proposed authenticated remote read sequence](images/m08-remote-admission.svg)

[Mermaid source](m08-remote-admission.mmd). The successful path shows verification,
bounded typed decoding, unchanged bridge checks and resource policy. Denials stop
before business effects; possible delivery followed by a lost/malformed reply is
OutcomeUnknown. Destination identity and original/delegated caller authority are
not interchangeable. This broader proposal does not mandate a protocol; M12 now implements one narrow
HTTPS node-read proof, not disk navigation or job submission. No exactly-once claim follows.

## Implemented template renderer

These views describe an **optional library and runnable development examples**, not
another deployed application or a new Forge terminal command. The library exposes reusable config/factory/registrar integration and has exactly
two unconditional dependencies: bootstrap and provider contracts. The opt-in
[single-shot CLI](../../../src/rust/kernel/forge-template/CLI.md) adds only its selected
contracts and is not pictured in this example-focused view. Its rendering engine
modules do not import those contracts. Application Task, description and bridge
imports remain dev-dependencies of the example and optional dependencies of the CLI.

### M09 — Architecture and Forge composition

![Implemented template library and development-only Forge composition](images/m09-template-architecture.svg)

[Mermaid source](m09-template-architecture.mmd). Arrows show construction, use or
module collaboration, not deployment edges. The upper panel is application-owned
example code: the host supplies explicit config and method registry to the public
registrar; consuming freeze precedes factory creation and template parsing. The
host wraps the configured renderer in its own task and singleton; the binding
acquires its lease only after header/admission/payload-kind checks. Help uses
admitted static metadata without acquisition or task execution. `RenderTask`
prepares the capability-local value tree from typed input; no I/O client or global
business enum is introduced.

The lower panel is the reusable library. `assembly` exports `RenderConfig`,
`register_renderer`, `RenderFactory` and `Renderer`; consumers import them without
copying an example. Factories share immutable schema/method membership and create
fresh parsed templates. Provider choice stays with the host; transient acquisition
does not reset shared callback state. The engine separates parsing from per-render
schema/data validation, expression preflight and execution. Custom callbacks are
trusted native code, not sandboxed or preempted by limits. See the [public API and
standalone consumer proof](../../../src/rust/kernel/forge-template/README.md#public-forge-integration),
[all38 builtin semantics](../../../src/rust/kernel/forge-template/METHODS.md) and
[composition example](../../../src/rust/kernel/forge-template/examples/registered_render.rs).

### M10 — Parse, validate, chain methods, render

![Implemented method-enabled template rendering sequence](images/m10-template-render.svg)

[Mermaid source](m10-template-render.mmd). This is a successful render with failure
stops described in the notes, not a claim that execution continues after an error.
The parser constructs a reusable AST without executing methods. Each render first
validates its explicit schema and context, then preflights expressions in **all**
branches, including skipped ones. Known builtin signatures are checked statically;
custom/dynamic results are checked when available. Method arguments are literals or
paths resolved in the context stack, not nested calls or prior method-result fields.

Each chained method receives the preceding result. An absent optional receiver
skips the entire chain; this differs from an existing null value passed to `default`.
A method result may select/iterate a section or become an interpolation. Escaped
interpolation receives one HTML-escaping pass **after** transformation; raw tags
bypass it, and literal template text is unchanged. This is not whole-document or
context-specific HTML safety. The private bounded buffer is returned only on
success; errors do not return a partial document, but cannot undo trusted callback
effects. Traversal/output budgets do not preempt callback allocation, blocking,
panics or destruction. See [limits and compatibility](../../../src/rust/kernel/forge-template/METHODS.md).

## Remote IDE proposal

M13–M17 and their PDF preserve the pre-implementation design record. See
[M18](#m18--implemented-configured-remote-ide-agent) for the actual first milestone.

[Proposal and acceptance gates](../../proposals/remote-ide.md) ·
[Six-page visual PDF](../../proposals/remote-ide-proposal.pdf).
These five views describe **new assembly and behavior**, not implemented remote
inspection. M11/M12 above remain the current local-IDE/loopback-network baseline.

| View | Focus | Source | Image |
| --- | --- | --- | --- |
| M13 | Two-machine C4-style context/container boundary | [Mermaid](m13-remote-ide-context.mmd) | [SVG](images/m13-remote-ide-context.svg) |
| M14 | Application and capability components | [Mermaid](m14-remote-ide-components.mmd) | [SVG](images/m14-remote-ide-components.svg) |
| M15 | Existing traits and proposed typed interface conversation | [Mermaid](m15-remote-ide-contracts.mmd) | [SVG](images/m15-remote-ide-contracts.svg) |
| M16 | Authentication, admission and project authorization | [Mermaid](m16-remote-ide-request.mmd) | [SVG](images/m16-remote-ide-request.svg) |
| M17 | Registrar staging, construction, readiness and shutdown | [Mermaid](m17-remote-ide-bootstrap.mmd) | [SVG](images/m17-remote-ide-bootstrap.svg) |

### M13 — Two-machine context

![Proposed two-machine Forge IDE context](images/m13-remote-ide-context.svg)

Process boxes are deployment boundaries, not crates. Amber marks proposed
behavior; gray is the human actor. This is a C4-style view, not strict C4 notation.
The proposed application owns both agent serving and its thin remote-client entry
point; today's `forge-ide` CLI remains local. Named nodes select explicit endpoint
configuration; project aliases select server-authorized rooted tasks, never paths
provided by the caller. No two-machine deployment is claimed yet.

### M14 — Components and module ownership

![Proposed agent and client components with reused IDE modules](images/m14-remote-ide-components.svg)

Arrows are **runtime calls**, not Cargo imports. The client application includes
its local admitted bridge binding before RemoteInspectTask; the remote agent repeats
its own authenticated destination checks. Compile-time direction is
`forge-agent → forge-remote-https → forge-ide::remote`, with agent also importing
IDE and core contracts. The proposed HTTPS IDE feature depends inward on the
optional typed conversation; IDE never imports HTTPS. This avoids a package cycle.
The agent supplies its finite payload/result sums, typed codec bindings and project
policy; the adapter must not import the concrete agent package. Bridge mechanism
is existing, but this combined host/binding is proposed.

### M15 — Typed interface shape

![Existing Task and IoClient with proposed remote inspection port](images/m15-remote-ide-contracts.svg)

Stereotypes distinguish actual traits from proposed names. This is a contract
sketch, not compilable Rust or a new core API. `RemoteIdeClient` fixes IoClient's
request/response/error types; `InspectReply` wraps the existing `ProjectReport`.
The existing node-specific client and destination remain supported. A new typed
agent dispatch/codec seam is required; today's HTTPS server is not already generic.
Provider leases retain their existing GAT constraints, separate from this diagram.

### M16 — Admitted inspection

![Proposed shared-entry inspection sequence](images/m16-remote-ide-request.svg)

The success path is conditional on every preceding gate. Verified TLS identity
is separate from operation and project authorization; project permission is checked
before inspection reads. Startup may already have opened explicitly configured
roots. The report is bounded and checked before client YAML output. A timeout does
not preempt native I/O or the synchronous parser, and metadata/type spellings may
expose sensitive information. Trusted configured projects remain the initial scope.

### M17 — Bootstrap and lifecycle

![Proposed configured agent bootstrap and lifecycle](images/m17-remote-ide-bootstrap.svg)

Registrars stage cohesive factories without resource creation, then consuming
freeze checks declared registration metadata. Explicit construction and policy/route
wiring precede readiness; freeze is not automatic graph execution. The depicted
host-scoped/singleton choice opens roots during assembly. Transients remain lazy
when selected. Shutdown stops admission and closes owned resources; grace exhaustion
must be reported rather than claiming synchronous callbacks can be forcibly canceled.

## Rebuild locally

The canonical renderer for these SVGs is **`mermaid-rs-renderer` 0.3.1 (`mmdr`)**, a native Mermaid parser/layout renderer supporting class, sequence and flowchart diagrams. It is not the official browser renderer and does not promise pixel parity with it. We use a deliberately small syntax subset and separately validate it with official **Mermaid 12.2.0**. No repository contents are sent to a rendering service. The official CLI was not usable in the restricted authoring host; no browser isolation was disabled. [Renderer documentation](https://docs.rs/mermaid-rs-renderer/0.3.1/mermaid_rs_renderer/), [Mermaid class syntax](https://mermaid.js.org/syntax/classDiagram.html), [sequence syntax](https://mermaid.js.org/syntax/sequenceDiagram.html).

From the repository root, with Rust/Cargo, Node 24 (24.15 or newer) and DejaVu Sans available:

```bash
D=docs/diagrams/mermaid
# Documentation tools only; neither modifies the application Cargo workspace.
cargo install mermaid-rs-renderer --version 0.3.1 --locked --root "$D/.tools"
npm --prefix "$D" ci --ignore-scripts --no-audit --no-fund
cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-doc-tools --bin forge-doc-tools -- mermaid-render --renderer "$D/.tools/bin/mmdr" --png-dir "$D/previews"
cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-doc-tools --bin forge-doc-tools -- mermaid-render --renderer "$D/.tools/bin/mmdr" --check
```

`forge-doc-tools mermaid-render` first runs the official grammar validator, then generates all registered SVGs in a temporary directory. It rejects active/external SVG references before writing the images and [hash manifest](render-manifest.json). `--check` independently rerenders and compares exact bytes and input hashes without changing tracked files. Fonts/platform changes can change layout: review the difference, do not silently bless it. PNGs are local previews; scalable SVGs are committed. Keep sources, configuration, manifest and images in the same change. **Inspect every render** for lost labels, clipping, ordering and semantics; parser success and matching hashes alone cannot prove visual correctness. Do not hand-edit generated SVGs.

## Implemented Forge IDE

![Implemented rooted project inspection and typed syntax report](images/m11-ide-inspection.svg)

[Mermaid source](m11-ide-inspection.mmd). Startup validates config, stages/freezes
the public factory, then explicitly opens the authorized root and constructs the
task/provider. Runtime header routing, local admission and variant checks precede
walking/reading. Help is admitted but selects no root/task. Task prepares typed
filesystem requests, the native client executes them, and the pure syn parser
exports declaration/member hierarchy, not expression bodies or semantic types.
The typed report becomes YAML only at the optional output boundary. Dashed edges
are ownership/result annotations, not additional entry points; no callbacks bypass
the bridge. The local policy flag is not authentication. Filesystem handles prevent
symlink traversal, not all snapshot/mount races, and parser budgets are not a
hostile-source execution sandbox. See [actual contracts and limits](../../../src/rust/ide/forge-ide/README.md).

## M12 — Implemented authenticated node-info boundary

![Implemented typed node-info over mutual-TLS HTTPS](images/m12-remote-node-info.svg)

[Mermaid source](m12-remote-node-info.mmd). The upper panel is explicit host
assembly through public registrars, consuming freeze, factories and chosen providers.
The lower panel is one successful typed call through `/forge/v1/dispatch`, not
per-task endpoints or alternate bypass paths. Bounded uniquely occurring HTTP
headers project routing/target/version/deadline metadata; the JSON body contains
only the typed payload and cannot override it. Only POST is currently supported;
other verbs fail with 405/Allow before task execution. Standard
TLS verifies certificate identity; the exact configured peer mapping is distinct
from the destination's operation policy. The same existing bridge performs header
lookup/admission/variant checks before injected observation. JSON and the private
runtime remain in the optional HTTPS adapter. One server owner services one
connection/request at a time; trusted synchronous callbacks are not preempted.
The client validates original metadata and target/incarnation. Unknown outcomes
are not retries, cancellation or durable acceptance. The demo is loopback-only
with ephemeral in-memory credentials, not a deployed daemon or an implementation
of all M08 delegation/resource-policy sketches. [Actual API and limits](../../architecture/remote-node-info.md).

## M18 — Implemented configured remote IDE agent

This view records the initial configured read-only milestone. The current agent also supports separate `ide.source` reads and explicitly opted-in managed writes; see the [agent guide](../../../src/rust/authoring/forge-agent/README.md) and current M25 view. The initial proof is not the full present capability inventory.

![Implemented agent composition and admitted request flow](images/m18-agent-implementation.svg)

[Mermaid source](m18-agent-implementation.mmd) · [Actual API, config and limits](../../../src/rust/authoring/forge-agent/README.md).
This is the implemented localhost-tested milestone following historical proposal
M13–M17, not a two-physical-machine deployment claim. The app owns typed command
sums and configuration. Public registrars stage a homogeneous project factory batch;
freeze precedes native root/listener creation. HTTP remains one POST gateway,
verified TLS identity is not a caller header, and project policy precedes reads.
Typed reports cross contracts; private DTOs and CLI YAML stay boundaries. Signal
shutdown checks admission before dispatch; trusted synchronous work cannot be
preempted. No remote jobs, mutations or additional verbs are implemented.

## Forge IDE UI proposal

> **Earlier visual snapshot; authoring rule updated 2 November 2026, 14:56 UTC.**
> M19–M24 and the PDF remain unchanged. In particular M20's authored web-source
> labels are superseded: application HTML/CSS/JS must be generated from YAML or
> Rust component declarations. Follow the [current UI skill](../../../.agents/skills/design-forge-ui/SKILL.md)
> and [updated proposal](../../proposals/forge-ide-ui.md), not the older
> authored-template/worker-JS advice below. The package and admission boundaries
> remain useful; these images do not establish an implemented generator.

[Canonical design](../../proposals/forge-ide-ui.md) · [Visual PDF](../../proposals/forge-ide-ui.pdf). **All browser/UI/host names below are proposed.** The existing configured agent is implemented and tested with two localhost processes, not certified for a physical deployment. Mission Control guides the Rust application / worker / presentation split; its wire protocol and template syntax are not reused as authoritative APIs. In colored flowcharts, amber = proposed and teal = existing; class/sequence stereotypes and captions supply their status.

### M19 — Package imports

![Proposed acyclic UI package imports](images/m19-ui-layout.svg)

[Source](m19-ui-layout.mmd). Arrows mean compile-time dependencies, not HTTP requests or deployment containers. The WASM/browser facade and native host both depend inward on the portable model; the host alone imports native IDE/HTTPS/core contracts. Build-only template integration is omitted for clarity and must not enter the WASM normal dependency tree. Existing agent is a separate runtime peer, not a host package dependency.

### M20 — Build versus runtime

![Proposed generation and runtime separation](images/m20-ui-build-runtime.svg)

[Source](m20-ui-build-runtime.mmd). Renderer factory/registrar assembly belongs to the build tool. Runtime host serves the completed manifest-bound assets without regenerating templates. Worker and DOM logic remain reviewed source modules; generated HTML never becomes a vehicle for injecting source-derived report text as executable markup.

### M21 — Request / effect / result

![Proposed typed browser request and admitted upstream call](images/m21-ui-request.svg)

[Source](m21-ui-request.mmd). Browser protocol and agent wire protocol are separate bounded codecs. Host checks its session/origin/allowlist and shared bridge; agent repeats TLS subject, operation and project admission. Only the current token may update the model. A response may be a typed application error even with HTTP200. Original expiry, target and correlation are checked, not reset at the host.

### M22 — UI state

![Proposed UI lifecycle with local cancellation](images/m22-ui-state.svg)

[Source](m22-ui-state.mmd). This compact state view omits teardown/startup error detail; the proposal's transition table is authoritative. Stale replies are ignored in every state, not a transition to Ready. Cancel/select invalidates the token before local fetch abort; this is not remote cancellation. Explicit Retry starts a new user operation; there is no automatic effect retry.

### M23 — Trust boundaries

![Proposed browser admission and existing service identity boundary](images/m23-ui-trust.svg)

[Source](m23-ui-trust.mmd). Initial host scope is a trusted single-user local session. The configured mTLS service identity is not an authenticated browser-user delegation. Session grants, host configuration and destination grants intersect. No keys in browser assets, arbitrary upstream URL/redirect relay, raw remote paths or caller-chosen identities are permitted. Static GET assets do not create extra task endpoints.

### M24 — Typed UI interface sketch

![Proposed portable model, transition and effect types](images/m24-ui-contracts.svg)

[Source](m24-ui-contracts.mmd). Illustrative UML-like names, not implemented Rust signatures. `UiEvent` and `UiEffect` are capability-owned enums; external JSON is only a codec. The pure reducer need not implement Task. The native admitted binding uses existing `RemoteInspectTask` and its injected `RemoteIdeClient`; it does not force native dependencies into WASM or a DI container into raw ABI exports.

## M25 — Generated UI implementation

![Current generated UI boundary](images/m25-ui-implementation.svg)

[Source](m25-ui-implementation.mmd). Rust/YAML declarations build the repository ABI5 IDE bundle. Main JS owns DOM/focus/lifetime; Rust/WASM owns accepted domain state; generated worker I/O reaches the admitted native host. The source agent, PostgreSQL Chat/Mail runner and optional Studio relay are separate native targets. Managed writes and Studio require configuration; a diagram edge does not enable them. Static Home/Design routes are generated documents, not per-task API endpoints. M19–M24 and the PDF retain the original proposal snapshot.

## Forge IDE workbench decomposition

[Component design checkpoint](../../design/forge-ide-components/README.md) · [components](../../design/forge-ide-components/components.md) · [transitions](../../design/forge-ide-components/transitions.md) · [current layouts](../../design/forge-ide-wireframes/README.md).

### M26 — Components and state ownership

![Current UI compositions](images/m26-ui-components.svg)

[Source](m26-ui-components.mmd). Composition names are design roles, not a crate/type per box. Actual typed primitives provide sheets, unified query mode, verified source, optional editor/review and Chat/Mail screens. Rust retains report/mode/source/edit guards. Pure components do not become registries or authorization boundaries.

### M27 — Screens, panels and navigation

![Current screens and document navigation](images/m27-ui-navigation.svg)

[Source](m27-ui-navigation.mmd). Chat/Mail/Workbench share `/`; Home/Design are same-tab documents reached through checkpoint/handoff. Returning resumes admission and restores supported state before a declared view entry. The entry fragment is consumed. Ordinary pane/tree navigation does not expose report IDs or create a global application history stack. Fatal recovery clears protected DOM and creates a fresh owned instance.

### M28 — Inspection lifecycle

![Current inspection, source and write guards](images/m28-ui-transitions.svg)

[Source](m28-ui-transitions.mmd). Report tokens/expiry gate acceptance. Query mode, filtering and local paging issue no remote request; source activation can prepare a separate admitted digest-checked read. Optional writes add native revision fencing, a durable receipt and reconciliation. Cancellation stops local waiting, not proven remote execution. The repository browser ABI is5 and HTTP protocol1. The dated live ABI4 checkpoint is unchanged by this source update.

### M29 — Documentation handoff and view entry

![Same-tab documentation handoff](images/m29-ui-docs-handoff.svg)

[Source](m29-ui-docs-handoff.mmd). Latest acknowledged drafts must correspond to the checkpoint before leaving. A bounded same-tab fallback differs from durable storage and from the separate Mail navigation snapshot. Return rechecks admission and source; it does not trust the local JSON as authority. The store is the configured runner/PostgreSQL path or documented in-memory fallback.

## Forge game physics implementation

The [physics reference](../../proposals/forge-game-physics.md) now describes the implemented Q16 movement/controller, collision queries, fixed-tick ordering, contact/animation bridge and same-tick published pose. General dynamic-body simulation and playable combat/climbing remain separate work.

| Current view | Source | Image |
| --- | --- | --- |
| Tick, collision and snapshot | [Mermaid](game-physics-tick.mmd) | [SVG](images/game-physics-tick.svg) |
| Contact and animation bridge | [Mermaid](game-physics-animation.mmd) | [SVG](images/game-physics-animation.svg) |
| Transform and pose authority | [Mermaid](game-physics-authority.mmd) | [SVG](images/game-physics-authority.svg) |

## Forge game asset pipeline implementation

The [asset reference](../../proposals/forge-game-asset-pipeline.md) separates offline cooking/publication, browser I/O, Rust digest/level verification and tick-boundary activation. Asset IDs, retained byte buffers and runtime generations have distinct meanings. Historical replay can require explicitly configured immutable archive bytes.

| Current view | Source | Image |
| --- | --- | --- |
| Validate, cook and publish | [Mermaid](game-asset-pipeline-cook.mmd) | [SVG](images/game-asset-pipeline-cook.svg) |
| Resolve, load and activate | [Mermaid](game-asset-pipeline-load.mmd) | [SVG](images/game-asset-pipeline-load.svg) |
| Identity and readiness | [Mermaid](game-asset-pipeline-contract.mmd) | [SVG](images/game-asset-pipeline-contract.svg) |

## Forge worker and main-thread ownership implementation

The [worker reference](../../proposals/forge-worker-ownership.md) records actual placement. IDE Rust/WASM executes in its JS worker. Room One currently executes WASM on the page thread and delegates asset/replay I/O to JS workers. Studio has an implemented Python/PostgreSQL static-web service but its browser controller is generated JS; a Rust/WASM policy migration remains pending. The diagrams do not invent backend Rust workers or shared global registries.

| Current view | Source | Image |
| --- | --- | --- |
| Owners and communications | [Mermaid](forge-worker-ownership.mmd) | [SVG](images/forge-worker-ownership.svg) |
| Game activation and replay handoff | [Mermaid](forge-game-worker-handoff.mmd) | [SVG](images/forge-game-worker-handoff.svg) |
| Studio submission, lease and publication | [Mermaid](forge-studio-worker-lease.mmd) | [SVG](images/forge-studio-worker-lease.svg) |

## Proposed coding-agent dispatch and usage

These six views are **proposals**, not installed coding workers or live account usage. They correspond to the embedded Mermaid in the [dispatch design](../../proposals/forge-coding-agent-dispatch.md) and [usage/limits design](../../proposals/forge-agent-usage.md); keep those contracts and editable sources aligned when behavior changes. Render with the pinned workflow above.

| View | Editable source | Rendered diagram |
| --- | --- | --- |
| Coding providers and ownership | [Mermaid](coding-agent-ownership.mmd) | [SVG](images/coding-agent-ownership.svg) |
| Coding task lifecycle | [Mermaid](coding-agent-lifecycle.mmd) | [SVG](images/coding-agent-lifecycle.svg) |
| Assignment to reviewed completion | [Mermaid](coding-agent-completion.mmd) | [SVG](images/coding-agent-completion.svg) |
| Quota/crash takeover | [Mermaid](coding-agent-takeover.mmd) | [SVG](images/coding-agent-takeover.svg) |
| Usage providers and collection | [Mermaid](agent-usage-providers.mmd) | [SVG](images/agent-usage-providers.svg) |
| Usage collection, read and refresh | [Mermaid](agent-usage-collection.mmd) | [SVG](images/agent-usage-collection.svg) |
