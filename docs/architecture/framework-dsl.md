# Forge composition DSL — starter reference

**Implemented Rust composition APIs with provisional broader notation.** Reviewed
against the repository on 18 November 2026. The composition vocabulary uses
ordinary typed functions/builders and statically linked modules. It is not a
universal host-container API or a parsed YAML/JSON module language. Concrete UI
components separately use the implemented `component!` macro and YAML style
tokens; that generator is not the proposed general module DSL. The registry/freeze
helpers below are real APIs, while illustrative module spellings remain provisional.

This page is the canonical reference for the framework-specific skills. Use the existing [blueprint](forge-framework-blueprint.md), [module contract](module-authoring.md) and [DI design](dependency-injection.md) when more detail is needed. The [bootstrap/registrar reference](bootstrap-registrars.md) documents the implemented small staging/typed-storage subset and the remaining assembly design.

## Implemented subset

The [Rust workspace](../../src/rust/README.md) exposes real `Envelope<P>`, `Header`, `Response<R>`, `Payload`, `AdmissionPolicy<C>`, `RegistryBuilder::freeze`, `Bridge::dispatch`, `Factory<T>`, `InstanceProvider<T>`, `Singleton`, `Transient`, `IoClient` and `Task` APIs, plus `forge_core::bootstrap::{PreparedGroup, Registry, Frozen}` (`Registry::register`, `Registry::freeze`, `Frozen::into_factories`). The original task/client example uses in-memory doubles; concrete later consumers use native I/O, HTTPS and file storage. `Payload::kind` is an explicit, pure capability-owned variant mapping, including nested application kinds. These core APIs alone supply no general module parser, automatic dependency resolution, provider pool, scheduler or async host. Authentication, deadline admission and durable acceptance now exist in selected capability/adapter compositions described below. The conceptual jobs notation remains proposed, not a supported API.

The optional [`forge-clients::disk`](../../src/rust/kernel/forge-clients/README.md) module is a real `IoClient`: typed requests execute native directory listing, cwd navigation and permission inspection. Its `DiskConfig`, factory and registrar remain implementation-owned. Core imports none of it. `forge-clients` hosts these system clients beside its other feature-gated adapters. The disk-enabled in-process consumer uses real temporary filesystem fixtures.

The [local application](../../src/rust/control-plane/forge-local/README.md) and [terminal adapter](../../src/rust/control-plane/forge-local/TERMINAL.md) implement configured node information/status, admitted command discovery and optional disk sessions. Node observations are capability-owned typed inputs/results; `forge-local` owns their sum with disk commands. A successful binding adds its descriptor to the same application catalog; terminal help obtains it through `system.commands`. The optional [local jobs module](../../src/rust/control-plane/forge-local/JOBS.md) implements a volatile pure counter with explicit stepping and trusted-local owner checks. It is not the separate [durable jobs capability](../../src/rust/runtime/forge-jobs/README.md), which supplies committed receipts and leased worker attempts using [verified subject contexts](../../src/rust/kernel/forge-core/src/access.rs). The [configured agent composition](../../src/rust/authoring/forge-agent/src/boot/host/server.rs) supplies node/project/source operations and explicitly granted managed writes over the optional mutual-TLS gateway. Physical deployment is configuration evidence in the [service inventory](forge-ide-system-inventory.yaml), not a property of these APIs. Broader delegation, remote jobs and automatic peer discovery remain future work. The [source ledger](forge-system-sources.md) preserves the original research provenance.

The optional [`forge-template`](../../src/rust/kernel/forge-template/README.md) now parses a
**template language with method extensions**, not the composition DSL. Its schema-checked rendering
`Value` tree is capability-local data, not an internal ingress fallback or a global
business enum. Its public `assembly` module exports typed config, configured-renderer
factory and registrar, with only bootstrap/provider dependencies in the default
library profile. The opt-in [template CLI](../../src/rust/kernel/forge-template/CLI.md)
uses typed scalar requests, an admitted shared bridge, injected native I/O and
a typed renderer-construction port; it does not expose a JSON payload fallback. The pure
engine modules remain separate; the example consumes these exports and adds
application-owned Task/metadata/bridge wiring. A standalone Cargo consumer proves
public imports and compile-time omission. File installation, source generation and schema-file formats are deferred; the
38 historical builtin methods and explicit custom method registration are implemented.

### Command description versus execution — implemented

[`DescribeCommand`](../../src/rust/kernel/forge-core/README.md) is separate from
`Task`: a task is one command stereotype, not a mandatory base class. Selected
node/disk tasks opt in; the discovery handler uses the same description without
being a Task. Plain pure tasks need neither metadata nor an I/O dependency.
`CommandDescriptor` owns an operation name, help text and named argument records
with semantic `DataType`, required/optional presence and descriptive defaults.
One enum-based task can declare several operations, each with its own arguments.

The application validates descriptions and derives successful binding/catalog
entries from them. The terminal's reusable help-option definition stays outside
business inputs. `COMMAND --help` / `help COMMAND` reads the admitted discovery
catalog and never calls that command's task/client. Startup factory validation
and console output still occur. Descriptions do not reflect Rust types, generate
arbitrary decoders, authenticate access or apply defaults to Rust enum fields;
explicit codecs plus tests maintain agreement with actual typed inputs.

## Label what exists

- **Implemented core:** actual public code and executed checks in the linked Rust workspace; only the documented subset.
- **Observed source pattern:** a mechanism found in a reviewed repository. Cite its report/source; inspected tests are not executed tests.
- **Proposed semantics / spelling:** the intended homelab behavior or illustrative syntax below, not an existing callable API.
- **Gap / unverified:** implementation, evidence or a decision still needed. Do not silently promote a design into working code.

## Shared vocabulary

| Term | Meaning and owner |
| --- | --- |
| Application / composition root | Selects concrete modules and dependencies; owns assembly/lifecycle, not business workflows |
| Capability | Cohesive policy/use cases, typed payload/result and consumer-owned ports; not necessarily a separate service |
| Module / starter | Optional cohesive capability/implementation package; owns its typed startup config, dependencies, factories and reusable registrar |
| Bootstrap / registrar | Application bootstrap configures and calls selected registrars; each registrar stages a complete cohesive factory group, without creating its clients |
| Startup configuration | Package-owned typed values/enums prepared at the application/environment boundary; separate from runtime command payloads |
| `Envelope<P>` | Canonical header plus a capability-owned Rust enum payload; JSON is only an optional external encoding |
| Route / binding | Header destination+version selects an allowed binding; it checks the expected variant before invoking the capability |
| `Bridge<P>` / operation registry | Shared admission and frozen allowed dispatch; not a domain switch or dependency service locator |
| Port | Consumer-owned behavior, outcomes and ownership contract |
| `IoClient` | Executes a preassembled typed request at an I/O boundary; may encode for that boundary, not assemble business content |
| `Task` | Pure computation or business orchestration through injected client contracts; owns request preparation, not concrete I/O mechanisms |
| Factory | Creates a typed value from explicit config and dependencies; errors remain visible |
| Provider / lease | Controls acquisition/reuse and valid resource use/release; scope is explicit, not inferred from a name |
| Assembly plan | Registry-owned typed nested tuple plus group metadata; consuming registration/freeze precedes explicit application construction, not heterogeneous service lookup |
| Trusted context / outcome | Verified identity and execution metadata / typed result with explicit completion or acceptance meaning |

These are roles, not a requirement for a trait or crate per row. Keep coherent capability internals together and meaningful external boundaries separate.

## Core semantics

**Request path:** in-process caller or selected thin adapter → typed envelope → shared bridge → registered binding → capability → owned ports/fan-out. No transport is required. An optional boundary codec converts external data without effects, using the registered header/version mapping.

**Routing:** header → allowed destination/version → authorization/deadline admission → expected enum-variant check → handler. Never guess or repair the route from the payload. Direct typed callers receive the same checks. No internal JSON/value-map or `Any` fallback. All entries in one registry share `P`; genuinely heterogeneous ingress may use a finite **application-owned** sum of selected capability enums, never a framework-global business enum. Unify heterogeneous results explicitly too.

**Tasks and clients:** `Task::run` is a synchronous operation, not a scheduled/durable job. A task may compute without any I/O dependency or prepare requests and call injected typed `IoClient::execute` interfaces. Clients own the I/O and required boundary encoding, not business payload assembly. The task/client contracts do not depend on envelopes or each other; a composition-owned handler may adapt an admitted variant into a task input. Errors can follow earlier effects; neither trait adds retries or atomicity.

**Bootstrap and dependencies (implemented narrow slice):** the application selects optional crates, loads typed config once, and invokes their registrars. Each stages a complete factory group, not running clients. The registry owns heterogeneous factories in a typed nested tuple with their metadata; consuming registration returns the unchanged original on conflict. Metadata is for validation, not `Any` lookup. Validate config, duplicates, required selections and explicit construction order; consume/freeze, construct clients, establish provider lifetimes, bind dependencies into task factories, construct tasks and finalize the existing route registry. Inject ready ports by default. No partial application is exposed. Automatic graph execution, full managed lifecycle and broad graph policies remain deferred; see the [implementation checkpoint and remaining plan](../roadmap/forge-framework.md#next-core-slice-bootstrap-and-registrars).

**Lifetime:** host-shared is per application; transient is not request scope; OS-thread locality is not async request locality. Pools need explicit capacity, exclusivity, cancellation, retained/reset state and close policy. `Arc` does not make `RefCell` concurrent; generic borrowed leases are not automatically dyn-compatible; ordinary `Drop` cannot await cleanup. Keep borrowed versus owned resources and shutdown responsibility explicit. Details live in the [DI contract](dependency-injection.md).

## Tiny worked model

**Proposed notation only—not executable Rust or a file format.**

```text
Application reference_app: P = JobsPayload, result = JobsOutcome
  Module jobs owns JobsPayload, jobs policy and JobStore port
    requires store: JobStore
    handler: JobsHandler(store)                   # constructor injection
    route jobs.submit @ 1 -> expects Submit -> submit_binding
    route jobs.status @ 1 -> expects Status -> status_binding
  bootstrap: call selected registrars with package-owned startup config
  registration: stage typed store/task recipes; do not construct resources
  store binding: typed build_store(StoreConfig), host-owned provider
  input: in-process driver -> Envelope<JobsPayload> -> Bridge<P>
  assembly: validate -> freeze plan -> construct/inject -> ready -> admit
```

A submit header with a status variant is rejected before handler effects, not rerouted. A matching explicit store override suppresses only its default; two explicit providers conflict. A memory store can support unit tests but cannot justify durable acceptance. Only an actual durable handoff/commit can do that. The names above are illustrative, not existing exports.

## Source grounding and next use

The reviewed framework/Mission Control have typed-request and explicit registration/assembly seams, not a general discovered registrar/container or this exact capability-enum envelope. Their successful composition is being refined, not replaced wholesale; [bootstrap lineage](reuse-map.md#bootstrap-and-registrar-lineage) separates source behavior from the next contract. Older Forge contributes provider/factory experiments, not a verified general container. HPVS distinguishes factories, providers and leases, but its operation freeze does not validate service dependencies and its retained-state `RefCell` pool is not a concurrent async pool. See [payload lineage](reuse-map.md#typed-payload-lineage) and [provider lineage](reuse-map.md#providerfactory-lineage). These are adaptation inputs, not compatibility guarantees.

Start with **[$wire-forge-providers](../../.agents/skills/wire-forge-providers/SKILL.md)** for Forge plug-and-play work. Use **[$model-forge-module](../../.agents/skills/model-forge-module/SKILL.md)** for capability modeling and **[$trace-forge-command](../../.agents/skills/trace-forge-command/SKILL.md)** for request flow. Check the linked implementations for the current public assembly APIs.

## Implemented IDE inspection composition

[`forge-ide`](../../src/rust/forge-ide/README.md) adds a cohesive optional capability:
`IdeConfig` → public `register_ide` → freeze → `InspectFactory` → chosen provider
→ `InspectTask<C>`. The task prepares rooted filesystem requests and passes source
to a computational Rust parser. Its CLI uses a local typed enum, shared header
bridge and `DescribeCommand`; YAML serializes the typed result only at the edge.
Core contracts and Task are unchanged. Root opening is explicit startup I/O,
walking/reading is admitted work, and a help invocation opens no root.

### Configured agent checkpoint

[`forge-agent`](../../src/rust/authoring/forge-agent/README.md) selects public node/project/HTTPS
registrars, freezes one typed assembly, constructs singleton handles and binds an
application-owned command sum. Runtime alias count is represented inside one
`ProjectFactories` group, not a runtime-varying tuple type. Named-node config stays
in composition; `RemoteInspectTask` consumes a typed target/alias. Its capability
contract owns no HTTPS/YAML. The shared header-directed front door performs
operation and project checks before inspection. This is implemented and tested
on localhost; the original PDF is historical proposal, not deployment evidence.
