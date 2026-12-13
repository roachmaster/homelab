# Forge Rust architecture — workspace index

Source baseline: [main 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
The ten peer Cargo manifests define 31 packages. Each workspace owns its
Cargo.toml and Cargo.lock; src/rust is an index, not a Cargo workspace.
The linked workspace guides describe public APIs and selected implementations.
This index describes source architecture, not live deployment certification.

## Workspace inventory

| Workspace | Packages | Responsibility |
| --- | --- | --- |
| [kernel](kernel/README.md) | forge-core, forge-foundation, forge-clients, forge-template, forge-macros | Contracts, providers, native clients and generation |
| [ci](ci/README.md) | forge-ci-common, forge-ci | CI contracts, planning and verification |
| [ui](ui/README.md) | forge-ui, forge-ui-web, forge-web-host | Portable presentation, WASM and HTTP hosting |
| [ide](ide/README.md) | forge-ide, forge-remote, forge-remote-https | Inspection, managed edits and authenticated transport |
| [runtime](runtime/README.md) | forge-jobs, forge-usage, forge-work, forge-postgres | Durable work, execution, publication and stores |
| [game](game/README.md) | forge-game-engine, forge-asset-pipeline, forge-playtest-web | Simulation, cooking and playtest infrastructure |
| [authoring](authoring/README.md) | forge-agent, forge-doc-tools, forge-repo-tools, forge-scene | Agent composition, governance, documentation and BDD |
| [infrastructure](infrastructure/README.md) | forge-host, forge-k8s | Native processes, cluster operations and release |
| [interfaces](interfaces/README.md) | forge-local, forge-mcp | CLI and MCP boundaries |
| [applications](applications/README.md) | forge-portal-web, forge-studio, forge-game-scout | Application-specific composition |

## Production dependency graph

Arrows point from consumer to dependency. This is the union of declared
normal Forge dependencies, including optional and target-specific edges,
not a resolved Cargo feature graph. Development-only edges are excluded.

```mermaid
graph TD
  CI[ci] --> K[kernel]
  UI[ui] --> K
  IDE[ide] --> K
  R[runtime] --> K
  R --> CI
  G[game] --> K
  G --> UI
  A[authoring] --> K
  A --> IDE
  I[infrastructure] --> K
  I --> CI
  I -.-> R
  F[interfaces] --> K
  F -.-> R
  P[applications] --> K
  P --> UI
  P -.-> IDE
  P -.-> R
  P --> G
```

Solid edges have at least one nonoptional normal dependency declaration;
dashed edges are exclusively optional at the workspace-pair level.
For example applications -> game includes Scout's mandatory engine;
Portal's game mount is optional. Target and feature selection still matter.
Workspace dependency tables may declare aliases used only in tests;
those declarations alone do not establish production edges.
Authoring's BDD and consumer tests cross into runtime, infrastructure,
interfaces and applications; CI also has runtime test dependencies.
Do not infer a production cycle from those test relationships.

## Build and verification order

The [shipping index](workspaces.yaml) supplies the repository's canonical
iteration order: kernel, ci, ui, ide, runtime, game, authoring,
infrastructure, interfaces, applications. This is a valid production
dependency-first sequence for the graph above. Cargo resolves package
dependencies automatically; the order is a review/checkpoint strategy,
not a requirement to manually link previously built binaries.

| Wave | Workspaces | Verification focus |
| --- | --- | --- |
| 0 | kernel | Core contracts, provider scope, client feature omission |
| 1 | ci, ui, ide | CI evidence, frame/transport contracts, rooted inspection |
| 2 | runtime, game, authoring | Durable transitions, simulation, generation and governance |
| 3 | infrastructure, interfaces, applications | Composition, ingress, release and application behavior |

Waves are production-oriented. Test dependencies can pull later packages
into earlier builds; do not claim independent test compilation or parallel
safety solely from this graph. A shared target directory may serialize Cargo
operations.

From repository root:

```bash
make fetch-locked
make check SET=kernel
make test SET=kernel
make check-deps
make check-cargo-locks
# Explicit peer manifest:
cargo test --manifest-path src/rust/runtime/Cargo.toml --workspace --offline --locked
# Full peer iteration:
for set in kernel ci ui ide runtime game authoring infrastructure interfaces applications; do
  cargo test --manifest-path "src/rust/$set/Cargo.toml" --workspace --offline --locked || exit 1
done
```

Default-feature tests are not all-feature or minimal-feature proof. Use the
workspace guides for targeted feature selections. Native, WASM, database,
broker, browser and installed-host verification have different prerequisites.

## Cross-workspace API map

| Boundary | Contract owner | Consumer / adapter |
| --- | --- | --- |
| Factory, provider, Task, IoClient, Bridge | kernel / forge-core | All composition roots |
| Process, filesystem, Git, broker clients | kernel / forge-clients | Runtime, infrastructure and authoring |
| CI policy and receipts | ci / forge-ci-common | Runtime publication and infrastructure release |
| View, frame, WASM ABI and asset generation | ui | Portal, Studio, playtest |
| Inspection, source and managed-write contracts | ide | Agent and Portal |
| WorkAdmissionPort, WorkDecisionPort, WorkReadPort | runtime / forge-work | PostgreSQL adapters and host composition |
| WorkerStorePort, WorkspacePort, RunnerPort | runtime / forge-work | PostgreSQL and native host adapters |
| UsageStorePort and provider metadata | runtime / forge-usage | PostgreSQL and worker composition |
| GameSimulation, CookProfile, PlaytestGame | game | Scout |
| BDD Steps and repository guards | authoring | Component tests and development gates |
| K8sRequest, HelmRequest, release contracts | infrastructure | Cluster CLI and release orchestration |
| MissionControlPort and MCP DTOs | interfaces | MCP backend and transport host |

## Composition roots and end-to-end flows

The following are conceptual integration paths, not a claim that every
configured route or deployment is active.

- Local: forge-local terminal -> typed command -> core bridge -> selected
  node/disk/job client. Local OS credentials are not remote authentication.
- IDE: Portal browser model -> generated worker transport -> native web host
  -> authenticated remote IDE gateway -> rooted inspection/source/write task.
  Managed writes require separate project authority and revision fences.
- Coding: MCP or Portal ingress -> runner/work admission -> durable
  PostgreSQL task/event state -> worker claim -> workspace and supervised
  execution -> result/stop evidence -> protected CI -> publication.
  Broker wakeups are not committed leases; CI plans are not receipts.
- Release: protected main evidence -> artifact admission and distribution
  -> role-specific staging -> restart/readiness -> activation or rollback.
  The infrastructure guide distinguishes Helm promotion and restart consumer
  role inventories.
- Game: Scout authored levels and recipe -> asset pipeline -> cooked manifest
  -> title WASM -> playtest host -> browser projection and replay.
- Studio: Portal relay -> Studio project/build admission -> role-scoped
  PostgreSQL store -> build worker -> signed bounded preview.

## Evidence and maintenance

Use Cargo manifests for package membership and dependency declarations,
public exports and implementation for API behavior, tests for exercised
behavior, and commit-bound receipts for verification. Deployment manifests
describe configuration; observed runtime state requires separate evidence.
Do not rewrite approved requirements merely to match an implementation defect.

When adding or moving a capability, update the owning workspace guide,
this index if a cross-workspace edge changes, the shipping index and
dependency policy as appropriate, and the relevant requirement/test evidence.
Keep core std-only and transport-neutral. Preserve consumer-owned typed
contracts, explicit factory registration and admission before effects.

The detailed guide below retains existing architectural invariants and
operational references. Historical verification is explicitly labeled.

## Detailed framework and operational reference

The execution and command-description
contracts are modules of `forge-core`. Optional source sets
include native tools, templates, remote adapters, verified access, durable jobs,
IDE inspection and managed editing, generated browser assets, the portal host,
and game runtime. The [shipping index](workspaces.yaml) lists ten Cargo workspaces. Each owns its package manifest list and a committed lockfile.

Typed registrars/freeze and explicit factory/provider injection are implemented
in normal consumer paths. The core remains std-only. Concrete capabilities own
their optional parser, serialization, native filesystem, TLS/runtime or model
process dependencies. A universal managed lifecycle framework, module parser and
generic remote scheduler remain proposals; durable acceptance and browser support
are no longer merely future targets.

The table below lists the core contracts. Concrete consumer sections follow,
with the [source-backed architecture inventory](../../docs/architecture/forge-framework-blueprint.md#current-implementation)
keeping implemented slices distinct from broader sketches.

| Package | Responsibility | Normal dependencies |
| --- | --- | --- |
| [forge-core](kernel/forge-core/README.md) | The contract layer in one crate: typed factories and provider/lease acquisition, narrow I/O boundary, static command descriptions, validated route/header and admission contracts, typed tasks, atomic factory-group registration and freeze, header-selected dispatch, verified access | Standard library only |

The bridge's provider/client/task uses and the task's client/provider uses
are intra-crate module references now; pure task consumers still have no
normal I/O dependency, and client adapters need no task model.
Production routing imports none of these abstractions. Factories, providers and leases stay in
one cohesive crate; they are not a class-per-package hierarchy. Capability enums
and ports live in consumers, not this framework. There is no JSON/value-map
payload fallback, transport library in core, global enum, global registry or service locator.

## Optional native system clients

[`forge-clients`](kernel/forge-clients/README.md) hosts the `disk` and `node` modules. `disk` does native list, pwd, client-local cd and permission inspection. `node` adds configured identity, compile-target facts and client-instance uptime; it does not claim machine health. Both are feature-gated, and the crate's default feature set is empty. The modules import forge-core contracts; core never imports them. No shell wrapper, process cwd mutation or file mutation API is included.

## Runnable local system

- [`forge-local`](interfaces/forge-local/README.md) owns explicit node/disk/optional-jobs composition, per-application providers, typed command/result sums and registered command descriptors. It imports the forge-core contracts and selected system modules; no core imports it.
- [`forge_local::terminal`](interfaces/forge-local/TERMINAL.md) supplies the ordinary `forge` binary using the local application and injected console I/O, with core-contract ownership. Its optional `durable-jobs` feature adds a separate Unix `forge-jobs` executable and the selected jobs/store/signal dependencies; those are not mandatory terminal or core dependencies.

```bash
cargo run --manifest-path src/rust/interfaces/Cargo.toml -p forge-local -- --help
cargo run --manifest-path src/rust/interfaces/Cargo.toml -p forge-local -- --node-id desk node.info
cargo run --manifest-path src/rust/interfaces/Cargo.toml -p forge-local -- --session
cargo run --manifest-path src/rust/interfaces/Cargo.toml -p forge-local --no-default-features -- node.status
```

The default terminal enables disk and jobs; `--no-disk` / `--no-jobs` omit them at assembly. `--no-default-features` omits both modules; add `--features jobs` or `--features disk` to select one. The node module is the `forge-clients` `node` feature. Discovery/help and commands all pass the same bridge. Status means the node client responded, not that all resources are healthy. [Local jobs](interfaces/forge-local/JOBS.md) are volatile pure counters, not OS processes; only explicit step advances computation. No network or destructive file operations are added.

## Optional verified access and durable jobs

[`forge_core::access`](kernel/forge-core/src/access/mod.rs) supplies a configured `Verifier`, an
`AuthenticatedBoundary` issuing private subject/deadline `Context` values, and
`RoutePolicy` exact-route grants. It imports only the `ingress` module. It does
not implement identity federation, delegated actors or a credential service.

[`forge-jobs`](runtime/forge-jobs/README.md) is a separate bounded durable sum-job
capability. Its private locked file store commits receipts/results, survives
reopen and fences leased attempts against cancellation, expiry and stale
completion. Typed store/worker registrars stage recipes before freeze; the Unix
terminal consumer chooses an operator verifier and private store, then injects
the acquired store into the bridge or owned worker. Automatic receipt expiration,
generic job programs and remote job delivery are outside this implementation.
This is distinct from `forge-local`'s volatile manually stepped counter.

## Optional authenticated node-info boundary

[`forge-remote`](ide/forge-remote/README.md) owns the synchronous typed client/task,
addressed call/reply and destination policy/bridge. [`forge-remote-https`](ide/forge-remote-https/README.md)
is a separately selected implementation owning standard HTTP/mTLS, private JSON
DTOs and a per-owner runtime. Public config/registrars stage its factories before
freeze and explicit construction. `make remote` runs one actual loopback call using
ephemeral in-memory demo credentials and exits. It accepts no endpoint/credential
ARGS; this is not a deployed agent or a remote filesystem/jobs API. Existing local,
template and default IDE consumers omit both packages. The core is still std-only.

## Configured agent application

[`forge-agent`](authoring/forge-agent/README.md) selects the node and IDE capabilities plus
an opt-in HTTPS IDE codec. `make agent` shows help; `serve --config FILE` constructs
an admitted node/project service, while `node.info` and `inspect` select a named
remote node. Public batch project registration stages one homogeneous factory group;
no runtime-length typed tuple or reverse capability-to-host dependency is needed.
Default IDE and HTTPS consumers still omit the new optional conversation/codec.
The service also registers bounded `ide.source` and optional Unix
`ide.managed_write` contracts. Managed writes require explicit project opt-in,
both read/write grants and a private workspace; they retain revision fences and
a durable operation journal. These are not arbitrary path or shell operations.
Automated two-process fixtures cover identities, alias permission, limits and
shutdown. Host-specific deployment evidence and credential provisioning remain
operational concerns in the service inventory.

## Optional template renderer

[`forge-template`](kernel/forge-template/README.md) implements bounded schema-checked
Mustache-like rendering with its own typed data model and a public `assembly`
module for typed config/factory/registrar integration. Only bootstrap/provider
are unconditional normal dependencies; the engine modules do not import them.
An optional [template CLI](kernel/forge-template/CLI.md) adds a feature-gated binary in
that same crate, invoked with `make template ARGS='methods'`. Default library
consumers do not select its Task/I/O/bridge/description contracts. It does not
replace ingress enums or write generated source. The
[`registered_render` example](kernel/forge-template/examples/registered_render.rs) consumes
public exports and adds application-owned task/description/bridge wiring. A separate
consumer fixture imports the API and proves capability omission; normal terminal
and demo dependency trees still omit it. The package README defines the exact
subset and differences from the historical renderer.

## Forge IDE inspection

[`forge-ide`](ide/forge-ide/README.md) is an optional application capability with a
rooted native client, injected inspection task, real Rust parser and public
config/factory/registrar. Its default library omits YAML/CLI; `cli` opts in to
`forge-ide inspect ROOT`. Internal reports are typed. `make ide ARGS='inspect .'`
emits YAML. Source reads and managed mutation contracts are separate modules;
Unix writer factories are explicitly selected by the agent. The local inspection
command remains structural analysis, not a shell or full compiler AST.

## Optional consumer proof

The former demo packages were removed. Current small consumer proofs are the
[`in_process`](kernel/forge-core/examples/in_process.rs) and
[`task_clients`](kernel/forge-core/examples/task_clients.rs) core examples. Normal native
composition is exercised by [forge-local](interfaces/forge-local/README.md) and the
[terminal adapter](interfaces/forge-local/TERMINAL.md) front door.

The application selects configurations/registrars before constructing resources.
`Registry<G>` owns metadata and typed groups together; a rejected complete group
returns the original builder unchanged. `Frozen<G>` yields the nested tuple only
after dependency-order checks. Construction stays explicit; dependent task recipes
bind client handles without changing `Factory<T>::create`. No global service map,
forced client for pure tasks or concrete transport is introduced.

## Root Makefile

From the repository root, run `make` for help. Requirements: **GNU Make**, a
current stable Rust toolchain with `rustfmt` and `clippy`. UI generation and QA also need Node.js and the `wasm32-unknown-unknown` Rust target. See the [browser QA guide](applications/forge-portal-web/tests/browser/README.md) for its full prerequisites. Make routes each Cargo invocation through its owning workspace and defaults to a shared build directory at `src/rust/target`. An explicit `CARGO_TARGET_DIR` overrides it.
All Cargo build/check/run commands use `--offline --locked`. Run
`make fetch-locked` once from repository root
to populate the dependency cache for all ten workspaces. Use `make check SET=interfaces` to check one workspace, or `make check-cargo-locks` to audit compatible pins, sources and registry checksums across all ten. Toolchain installation itself needs network
access when the selected toolchain is not already available.

| Target | Behavior |
| --- | --- |
| `build`, `check` | Cargo build/check, all targets of selected packages |
| `fmt`, `fmt-check` | Format or check the entire workspace; `fmt` edits source |
| `lint` | All-target Clippy with warnings denied |
| `test`, `test-release` | Debug/release tests, including applicable doctests |
| `doc` | No-dependency Rustdoc with warnings denied |
| `check-deps` | DAG, consumer feature trees and negative guard fixtures |
| `ci` | Fixed full-workspace and minimal-feature checks below |
| `run`, `session` | Forge terminal command / interactive session |
| `template`, `ide` | Opt-in capability CLIs; default is help |
| `asm` | Selected library or binary release assembly |
| `ui-qa` | Rebuild matching inputs and run the ordered headless Chrome acceptance groups; fresh safe reports |
| `ui-qa-check` | Reporting/cleanup regression tests; no browser pass implied |

### Select packages and features

Ordinary build/check/lint/test/doc targets default to **the workspace with each
package's default features**. `PACKAGE` selects one exact Cargo package;
`FEATURES` is Cargo's comma- or space-separated feature list. Booleans accept only
`0` or `1`. `ALL_FEATURES=1` is exclusive with `FEATURES` and
`NO_DEFAULT_FEATURES=1`, so conflicting selections fail rather than silently win.
Use a single package for reliable feature omission: workspace builds unify the
features required by every selected consumer.

```bash
make test PACKAGE=forge-core
make test ALL_FEATURES=1
make test PACKAGE=forge-clients NO_DEFAULT_FEATURES=1 FEATURES=node
make run ARGS='--node-id desk node.info'
make run NO_DEFAULT_FEATURES=1 ARGS='--help'
make session ARGS='--cwd "/path with spaces"'
```

`run`/`session` always select the `forge-local` terminal, ignoring `PACKAGE`;
`run` defaults to `--help`. For `session`, `ARGS` holds startup options, not a
command; the helper appends `--session`. `ARGS` is tokenized with POSIX-style
quoting by the repository tool, **not evaluated by a shell**: no variable expansion, globbing,
pipes or command substitution. Make itself remains a trusted developer interface;
do not feed untrusted Make expressions/variable definitions to it. Inside the
running terminal, the separate literal-path session grammar still applies.

### Generate actual assembly

```bash
make asm                                              # forge-clients --lib
make asm PACKAGE=forge-local ASM_TARGET=bin:forge    # concrete application
make asm PACKAGE=forge-clients FEATURES=node NO_DEFAULT_FEATURES=1
make asm NATIVE=1                                      # explicit host-CPU tuning
```

The helper validates an exact workspace package and **one** target (`lib` or
`bin:<name>`), then runs stable `cargo rustc --release ... -- --emit=asm=...`.
Each invocation gets a fresh directory beneath ignored `src/rust/target/asm/` and
prints its nonempty `.s` path; its own build directory prevents stale artifacts
from another feature selection being reported. It does not delete earlier output
or commit generated files. These are the selected target's emitted instructions,
not a whole-program/dependency disassembly; optimized/inlined generic trait code
may be absent until monomorphized in a concrete consumer. Choose the terminal
binary when inspecting concrete task/bridge instantiations. These constraints
follow [Cargo's single-target rustc forwarding](https://doc.rust-lang.org/cargo/commands/cargo-rustc.html).

Default generation adds no CPU-specific tuning and uses the installed toolchain's
host target; it is not Raspberry Pi cross-compilation or a portability test.
`NATIVE=1` adds `-C target-cpu=native` to the selected crate, which may produce
instructions unavailable on other CPUs. Existing `RUSTFLAGS`/Cargo configuration
can also affect output. See [rustc code-generation options](https://doc.rust-lang.org/rustc/codegen-options/index.html#target-cpu).

### CI, not deployment

`make ci` deliberately ignores `PACKAGE`/feature overrides and runs:

1. Repository-tool regression tests, workspace format check and dependency guard
   (including negative fixtures).
2. All-feature workspace build, check, strict Clippy, debug/release tests and
   strict no-dependency Rustdoc.
3. Node-only terminal tests/Clippy and local-application tests, plus separate jobs-only and disk-only terminal tests/Clippy.
4. Core examples and public consumer proofs within the all-target workspace gates;
   removed demo packages and their old feature combinations are not CI inputs.
5. Node-only system tests and optional UI facade default-profile checks.
6. Deterministic generated assets, JavaScript grammar, actual WASM ABI and isolated worker-fault tests (`make ui-check`).
7. Headless-QA reporting/orchestration regressions (`make ui-qa-check`).

Actual sandboxed browser execution remains a separate gate: `make ui-qa` locally
or the [browser workflow](../../.github/workflows/ide-ui-browser.yml). See the
[QA guide](applications/forge-portal-web/tests/browser/README.md) for prerequisites, stable scenario
inventory, safe artifacts, failure categories and real-versus-injected evidence.

The retained [GitHub Actions definition](../../.github/workflows/rust.yml) is
disabled. Native protected verification and stage ownership are documented in the
[pipeline guide](../../docs/architecture/ci-pipeline.md). Make checks do not deploy
services or grant source approval by themselves.

## Run and check

Use the repository-root peer-manifest commands above. For individual core examples:

```bash
cargo run --manifest-path src/rust/kernel/Cargo.toml -p forge-core --example in_process --offline --locked
cargo run --manifest-path src/rust/kernel/Cargo.toml -p forge-core --example task_clients --offline --locked
```

The `in_process` example constructs a capability-owned greeting enum, factory and host-owned
provider, injects the ready port into a handler, registers it and invokes the same
typed bridge entry point an adapter would use. Its correlation ID survives into
the response. The second example wraps a `Task` behind the bridge: injected fake
clients fetch data and record a request prepared by the task, without network or
disk operations. Neither example claims durable acceptance. The explicit demo
policies are **not authentication**.

### Historical local verification record — 18 November 2026

The earlier guide reported Rust/Cargo **1.99.1** on Linux and **493 reported
unit/integration results and nine doctests** (four compile-fail, five runnable).
These are retained historical claims, not the current toolchain requirement,
current test totals or fresh execution evidence for this documentation change.
The [current implementation reference](../../docs/design/implementation-status.md)
separately records the last qualified deployment. That earlier record included
separate public-consumer checks in debug/release, local application and terminal; the pure and node-only
consumers are additionally checked separately. The inherited Unix special-socket
fixture self-skipped on this local host because socket creation returned EPERM; it
is not counted as exercised behavior. Actual browser acceptance is a separate
workflow, not inferred from these results. The suite covers invalid
metadata, typed success/correlation, unknown route/version, denied admission,
header/variant mismatch, preserved duplicate binding, typed error propagation,
nested application sums, factory substitution, scope identity and lease cleanup.
Client/task tests add pure computation, unchanged non-Clone prepared requests,
fetch/send sequencing, typed error causes, client substitution and no client
effects after rejected bridge admission. Bootstrap tests add late multi-binding
conflict preservation, typed recovery after rejection, missing/self/forward
requirements, freeze restrictions, config/default selection, lazy transient
creation, startup failure cleanup, and actual optional dependency omission.
Local system tests add native/configured node observations, substituted provider failures, catalog/binding consistency, actual terminal process commands and stateful sessions, bounded input and escaped native names. Command-description checks add non-Task reuse, per-operation metadata validation, declared argument/codec agreement, typed help options and zero business-client calls while rendering admitted help. Native disk tests add real temporary-fixture listing/navigation/permission checks, non-UTF8/symlink cases on Unix, isolated sessions and admission-before-cd; fake substitution tests remain separate evidence. Windows-specific cases are present but not executed on this Linux host.
No minimum-supported-Rust-version guarantee or production certification is claimed.

## Command description is not task execution

[`DescribeCommand`](kernel/forge-core/README.md) is an independent, object-safe trait
returning static per-operation descriptors. It is **not a `Task` supertrait**;
existing pure tasks remain valid without metadata. A selected task may implement
both traits, while non-Task operations (the local discovery handler) reuse the
same description contract. Neither contract imports the other.

Descriptions own names/help and named arguments with semantic types (`Path`,
`Bool`, `I64`, etc., or an explicit custom type label), required/optional presence
and descriptive defaults. Node/disk enum-based tasks expose one descriptor per
operation, not one ambiguous argument list for all variants. These are authored
contracts, not Rust reflection or a universal schema/parser: `Task::Input` remains
the compiled execution type, and tests check each adapter mapping against metadata.

`forge-local` validates each selected descriptor and derives its route/catalog
entry from it; duplicate or invalid descriptions do not partially add a binding.
The terminal adapter obtains that catalog through admitted `system.commands`, renders
usage/help from it, and keeps explicit typed decoders. Reusable `-h`/`--help` option
metadata is owned by the terminal, not a field forced into business inputs.
Help never calls the selected task/client; application startup/factory validation
and console output still occur. No authorization, automatic deserialization,
default insertion in Rust task inputs or effect-safety proof comes from metadata.

## Task/client boundary

`Task::run` owns computation or business orchestration and prepares typed client
requests. `IoClient::execute` takes a prepared request and owns I/O execution; a
real adapter may perform required boundary encoding, not business payload
assembly. Capability-owned inputs/results/errors keep both traits generic.
Clients are injected interfaces, never arbitrary services looked up during a
request. This separation is a behavioral contract, not a compiler proof that an
implementation is pure or that a future client respects its semantics.

## Implemented invariants and limits

- `Header` and `RouteKey` constructors reject empty/whitespace/control-containing
  or over-256-byte tokens, and zero contract versions. Identity is not a header
  field. Trusted context arrives separately from the embedding host.
- The header selects an exact route/version, then the mandatory injected policy
  runs, then the registered expected kind is compared with `Payload::kind`, before
  invoking the handler. `kind` is a capability-owned **pure, faithful variant
  classifier**. Test it exhaustively, including nested application variants;
  the framework cannot verify arbitrary trait implementations or authenticate a
  caller-created context. Admission callbacks, classification/equality and
  handlers are trusted application code; their panics propagate, with no catch
  boundary or rollback guarantee.
- Duplicate registration rejects without replacing the old handler or expected
  kind. Consuming `freeze` fixes operation membership only. No public handler
  lookup or alternate unchecked dispatch API is exposed.
- Handler closures are stored without `Send`/`Sync`; the bridge cannot be shared
  across threads unchanged. Handlers receive payload and context, not the header;
  header-dependent business metadata is a future explicit API decision.
- Typed handler errors are preserved. A handler failure can follow effects; the
  bridge does not roll them back. Response metadata is copied on success; callers
  retain their own request metadata when handling an error.
- `Singleton` shares a prebuilt value per provider; `Transient` constructs on
  acquisition. Borrowed leases cannot outlive their owner. Owned transient values
  may still share captured backing state. Ordinary destruction is synchronous.

`forge_core::bootstrap` validates assembly binding metadata, not a route-descriptor
catalog. The local application now registers its presentation descriptors together with checked bindings and tests that every advertised command is invokable; this is an application-specific guarantee, not a generic core catalog. Existing bridge registration still rejects route duplicates; the demo
tests its known route set. Metadata cannot prove arbitrary factory code follows
its declarations. Registrar purity and construction/drop order are tested behavior,
not a sandbox or automatic teardown guarantee. Runtime effects are never rolled back.

**Still outside the generic core:** a module/DSL parser, universal container,
automatic dependency resolution, generic override/default engine, route-descriptor
coverage validator, provider pools, async dispatch or `Send`/`Sync` handler
hosting, broad federation/delegation and a universal supervised lifecycle.
Header-level deadline/cancellation/idempotency enforcement is not silently added
to every core request. Selected remote, access, jobs, model and host capabilities
implement their own explicit wrappers, persistence and ownership contracts.
Durable receipts, managed content writes and owned workers now exist in those
concrete packages; their existence does not promise generic remote execution.

The dependency guard checks the compile-time crate graph and resolved consumer
profiles. Bootstrap separately validates declared assembly order rather than
auto-wiring a runtime service graph. Source support, executed acceptance and live
operational configuration remain distinct evidence.
## Continue without growing a catch-all core

Place new Rust packages under `src/rust/<compartment>/<package>/`. Keep public
contracts narrow and group related internals in modules. Add another crate only for a real consumer or enforceable
dependency boundary. Test consumer policy with its owned enum/ports; test a real
adapter against its actual dependency when one is introduced. Do not turn this
example into the durable jobs application or algorithm platform by default.

See the [DSL semantic reference](../../docs/architecture/framework-dsl.md) for the
larger proposed model and the [source-set guide](../README.md) for organization.

## Generated IDE and portal

[`forge-portal-web`](applications/forge-portal-web/README.md) owns the [portable event/view/effect model](applications/forge-portal-web/MODEL.md), the WASM worker facade and optional native asset generation. Its [native host](applications/forge-portal-web/HOST.md) owns session, static-asset and command handling with mTLS credentials. The three packages under `ui/` provide the shared model, declarative web emitters and loopback host primitives.
The browser gets portable report metadata, never native paths as authority or keys.
Application HTML/CSS/JS is generated from Rust/YAML declarations. Portal
navigation exposes Agents, Workbench, Home and Design. Legacy Chat links
resolve to Agents without Chat I/O. Workbench's
verified source viewer remains separate from its bounded textarea editor:
`OpenDocument`/`SetDocument`/`SaveDocument`/`CloseDocument` carry model-owned identity
and drafts. Native saves require the managed-write authorization path. A general
third-party editor-widget or LSP integration remains future work.

Root `make ui-build` creates new deterministic assets under ignored target;
`make ui ARGS='serve --config /absolute/ui-host.json'` runs the native host.
`make ui-check` requires Node and the installed `wasm32-unknown-unknown` target; it
compares two generated outputs, checks JS grammar and executes the actual WASM ABI
plus isolated simulated worker faults. It is now part of `make ci`. Actual browser
journeys remain a distinct integration gate. No command provisions operational
certificates, alters trust stores or deploys a public service.
