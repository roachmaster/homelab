---
name: model-forge-module
description: Explain the evolving Forge composition DSL or model a capability/module, pure task, injected-client workflow or bootstrap/registrar assembly. Separate observed source patterns from proposed homelab semantics and syntax; this starter skill does not imply a DSL parser or runtime exists.
---

# Model a Forge module

**Provisional starter.** Read the [canonical DSL reference](../../../docs/architecture/framework-dsl.md) for shared vocabulary and status labels. Keep this repository-local skill with that reference; if it is missing, report the gap rather than inventing a DSL.

Start with [Wire Forge Providers](../wire-forge-providers/SKILL.md) when the
module adds or changes a runtime dependency.

## Implemented task/client pattern

[Task](../../../src/rust/kernel/forge-core/src/task.rs) has associated `Input`, `Output`, `Error` and `run(&self, input)`. [IoClient](../../../src/rust/kernel/forge-core/src/io_client.rs) has `Request`, `Response`, `Error` and `execute(&self, request)`. These synchronous contracts exist; the full composition DSL remains proposed. The `task` and `io_client` modules have no dependency on each other. A consumer capability imports both only when its task uses clients; a pure task requires no I/O contract or envelope.

For command-facing names/arguments/help, use the separate [`DescribeCommand`](../../../src/rust/kernel/forge-core/README.md) contract, not a `Task` supertrait. A task is one execution stereotype; non-Task handlers can reuse descriptions and pure tasks need not provide them. Declare each enum operation separately, with named semantic argument types and required/optional/default meaning. Treat these as authored metadata, not reflection over `Task::Input`; derive registration/help from the same descriptor and test explicit codecs for drift. CLI help-option definitions stay in presentation, not business inputs.

For bootstrap work, read the [registrar implementation/reference](../../../docs/architecture/bootstrap-registrars.md). Model application-selected packages → typed startup config → registrar-staged cohesive factory groups → validation/freeze → explicit client/provider/task construction. Concrete clients, their dependencies/config/factories and reusable registrar live in optional implementation crates, never mandatory core. Contract-only crates need no empty registrar. The sixth core crate now owns typed factory-group tuples and metadata in a consuming registry; conflicts return the original builder. The optional demo has real package registrar functions. This is not automatic graph execution or a universal container.

For native system clients, use [`forge-clients::disk`](../../../src/rust/kernel/forge-clients/README.md) as the implemented optional-module example. Related low-level clients may cohabit cohesive modules; do not move concrete clients into the six core contracts. Tasks prepare requests; filesystem execution and client-local cwd remain at the disk boundary.

For hosted-system expansion, consult the [research plan](../../../docs/architecture/forge-system-plan.md): the narrow local node/status slice now exists in `forge-clients::node`, assembled by `forge-local` and exposed through `forge_local::terminal`. Inspect these APIs rather than extending their status into production health. The optional [local jobs module](../../../src/rust/control-plane/forge-local/JOBS.md) now implements a bounded counter with explicit stepping and volatile owner-scoped records; generic jobs and remote execution remain proposals. The [configured agent](../../../src/rust/authoring/forge-agent/README.md) now composes node.info and allowed-project IDE inspection using optional typed conversation/HTTPS modules; two localhost processes are tested, not a physical-host deployment. Runtime-length project configuration stages one homogeneous factory group rather than growing a typed registry tuple in a loop. Keep remote CLI composition in the application so capability contracts never import their HTTPS adapter. Keep Task independent of the stepper and local owner selection distinct from authentication. Keep application jobs distinct from OS processes and local contracts distinct from remote failure/identity semantics; do not turn this plan into permission to implement later phases.

## From analysis to module responsibilities

Start with one actor goal and one observable success outcome. List the domain rule, its owner and the failure behavior before choosing a task, client or provider. A task is a useful control role when it coordinates collaborators. A policy can be a pure function or a domain operation. An ingress boundary translates the interaction and the I/O client owns its external effect. Choose each role from the use case rather than expecting one class or crate per analysis role.

For a change to existing code, trace requirement → owner → contract → acceptance case. In the reverse direction, give each new contract or collaborator a reason to exist. Use the [Forge analysis and design guide](../../../docs/architecture/analysis-and-design.md) for the worked example.

## Workflow

1. Identify the requested explanation, feature or review slice and its success guarantee. Inspect actual APIs/manifests when supplied; do not describe proposed names as existing exports.
2. Name the capability, owned payload enum/result and consumer-owned ports. Map header destination/version → expected variant → binding → use case. For task/client modeling, keep pure computation free of I/O requirements. Tasks prepare business requests and orchestrate injected typed clients; clients execute prepared requests and own only boundary encoding/I/O, not business payload assembly.
3. Describe required dependencies, selected factory/provider, typed config, override points and lifecycle owner. Composition wires; it does not perform the business workflow.
4. Keep package imports, assembly/lifetime order and runtime request flow distinct. Use modules for small internals; neither a module nor a crate automatically means a service.
5. Preserve typed shared ingress and transport neutrality. One heterogeneous registry needs a finite application-owned payload sum and explicit result unification, not a framework-global enum or JSON fallback.
6. State the smallest proof and gaps: successful typed call, rejection before handler effects, assembly failure without partial publication and a relevant substitution. Label proposed checks versus executed evidence.

Deliver a short model: **status/evidence; capability; routes; required/provided dependencies; assembly order; package boundaries; checks/gaps**. For a simple explanation, one example is enough. Use [module authoring](../../../docs/architecture/module-authoring.md) only when more detail is needed.

For delivery of a reusable capability, use [Expose Forge Capability](../expose-forge-capability/SKILL.md): verify public library config/factory/registrar exports and a separate consumer import proof. Example-local assembly alone is not that deliverable.

## Small example

Adding `notifications.send` beside jobs means a notifications-owned enum and `Delivery` port, a registered header/variant binding, and explicit dependency wiring. If they share one ingress, the application may extend its local `AppPayload` sum. Do not change bridge business logic or add a transport just to demonstrate extension. Clarify whether success means delivered, attempted or durably queued when that changes the model.

Any DSL spelling remains illustrative until verified against implementation. This skill does not authorize code generation, source refactors, installation or publication beyond the current request.
