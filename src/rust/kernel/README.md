# Kernel workspace

The kernel set supplies the reusable foundations of Forge: typed contracts,
explicit startup composition, provider lifecycles, selectable I/O clients,
bounded template rendering, and compile-time source generation. Higher-level
workspaces supply business capabilities and compose these building blocks into
applications.

This is one of the repository's ten peer Cargo workspaces. Its five packages
are declared in [Cargo.toml](Cargo.toml), with their own [Cargo.lock](Cargo.lock).
Run Cargo with this workspace's manifest; there is no shared `src/rust/Cargo.toml`.

Reviewed against [`main` at `0c3812dd`](https://github.com/roachmaster/homelab/commit/0c3812ddad88d13bdc24664f9cbf047a095c0afa).
The descriptions below were checked against manifests, implementations, tests,
and consuming code. Source links identify the contracts behind each section.

## Packages and their responsibilities

| Package | Purpose | Main public surface | Direct dependencies within this set |
| --- | --- | --- | --- |
| [`forge-core`](forge-core/src/lib.rs) | Small synchronous contracts for construction, execution, routing, admission, and registration. | `provider`, `io_client`, `task`, `command`, `ingress`, `access`, `bootstrap`, `bridge`. | None; its manifest has no dependencies. |
| [`forge-foundation`](forge-foundation/src/lib.rs) | Reusable provider lifecycles and explicit environment wiring. | `Provide`, `ProviderRef`, lifecycle providers, `EnvBuilder`, `Assemble`, `Slot`, decorators. | `forge-core`. |
| [`forge-template`](forge-template/src/lib.rs) | Schema-checked rendering with finite traversal and output budgets. | `Template`, `render`, `Value`, `Schema`, `Limits`, `MethodRegistry`, `assembly`; optional `cli`. | `forge-core`. |
| [`forge-macros`](forge-macros/src/lib.rs) | Generate Rust at compile time from YAML data, a template, and a schema. | The `render_template!` procedural macro. | `forge-template`. |
| [`forge-clients`](forge-clients/src/lib.rs) | Select concrete I/O implementations and expose typed operation facades. | `FacadeConfig`, `register`, `FacadeFactory`, `FacadeProvider`, feature-gated client modules, spies. | `forge-core`, `forge-macros`. |

The macro dependency is used for compile-time generation; it is not a runtime
service. `forge-core` uses the standard library, so dependency-free does not
mean `no_std`. The entire set is not pure computation: the selected clients can
access files, start processes, verify credentials, or connect to a broker.

All five packages inherit edition 2021, `publish = false`, and the workspace's
`unsafe_code = "forbid"` lint. The repository's
[toolchain file](../../../rust-toolchain.toml) pins the compiler and components.

## How the pieces fit together

An application chooses implementations at its composition root and keeps
request handling separate from construction:

1. Build typed configuration and call the selected registrars. A registrar
   returns a `PreparedGroup` containing factory recipes and binding metadata.
2. Register groups in dependency order with `forge_core::bootstrap::Registry`.
   Freeze the complete plan to check required bindings and ordering.
3. Extract the factories, construct resources explicitly, and inject ready
   collaborators into tasks. Retain a provider when acquisition during execution
   is part of the consumer's contract.
4. Bind the application's routes with `forge_core::bridge::RegistryBuilder`.
   Each binding states an exact route/version and expected payload kind.
5. Freeze route membership and dispatch through a `Bridge` with the host's
   admission policy and trusted context.

The bootstrap registry and route registry are different types. Freezing a
startup plan does not create resources; freezing routes does not validate
startup dependencies. Neither operation automatically executes a dependency
graph. Ownership, construction order, readiness, and cleanup remain explicit
application responsibilities.

The [local application](../interfaces/forge-local/src/application.rs) uses the
client facade for its node and optional disk operations. The
[registered renderer example](forge-template/examples/registered_render.rs)
shows the complete path from renderer registration to a typed task and admitted
dispatch. The [bootstrap reference](../../../docs/architecture/bootstrap-registrars.md)
explains the wider composition convention.

## `forge-core`: contracts and request execution

### Public module API

| Module | Principal exports | Contract |
| --- | --- | --- |
| [`provider`](forge-core/src/provider/mod.rs) | `Factory<T>`, `InstanceProvider<T>`, `Singleton<T>`, `Transient<F>`, `OwnedLease<T>` | Construct an instance, then acquire it through an explicit lifetime policy. |
| [`io_client`](forge-core/src/io_client/mod.rs) | `IoClient` | `execute(request)` performs an already prepared request and returns its typed response or error. |
| [`task`](forge-core/src/task/mod.rs) | `Task` | `run(input)` executes capability logic with associated input, output, and error types. |
| [`command`](forge-core/src/command/mod.rs) | `DescribeCommand`, `CommandDescriptor`, `ArgumentDescriptor`, `DataType`, `Presence`, `validate_descriptors` | Describe command names, arguments, and help independently of parsing or execution. |
| [`ingress`](forge-core/src/ingress/mod.rs) | `RouteKey`, `Header`, `ResponseHeader`, `Envelope<P>`, `Payload`, `Response<R>`, `AdmissionPolicy<C>` | Carry validated routing/correlation metadata and a consumer-owned payload through admission. |
| [`access`](forge-core/src/access/mod.rs) | `Verifier`, `IdentityFacts`, `AuthenticatedBoundary`, `Context`, `Grant`, `RoutePolicy` | Turn verified evidence into a bounded authority context and enforce subject-to-route grants. |
| [`bootstrap`](forge-core/src/bootstrap/mod.rs) | `PreparedGroup`, `GroupInfo`, `Registry`, `Frozen`, `Rejected`, `FreezeRejected` | Stage typed factory groups and validate their declared bindings and order. |
| [`bridge`](forge-core/src/bridge/mod.rs) | `RegistryBuilder`, `Registry`, `Bridge`, `DuplicateRoute`, `DispatchError` | Freeze route membership and dispatch admitted requests to registered handlers. |

`Factory<T>::create(&self)` returns `Result<T, Error>`. A closure with that
signature can implement the factory contract. `InstanceProvider<T>::acquire`
returns a lease implementing `Deref<Target = T>`; its generic associated lease
type means the trait is not dyn-compatible.

`Singleton::new(value)` owns an already constructed value and lends `&T`.
`Transient::new(factory)` constructs a new outer value on every acquisition and
returns an `OwnedLease<T>`. Captured dependencies may still be shared. Neither
scope adds a global singleton, synchronization, pooling, or asynchronous cleanup.
See the [contracts](forge-core/src/provider/contracts.rs) and
[scope implementations](forge-core/src/provider/scopes.rs).

### Startup validation

`PreparedGroup::new(id, provides, requires, factories)` validates group metadata.
Each successful registration extends a statically typed nested tuple of factory
groups. Duplicate group names or conflicting bindings return the original plan
and rejected group through `Rejected`, rather than replacing prior registrations.

`Registry::freeze()` rejects missing requirements, self-dependencies, and
requirements supplied by a later group. It does not reorder the groups. After
success, `Frozen::into_factories()` returns the recipes for explicit construction.
The implementation is in [bootstrap/registry.rs](forge-core/src/bootstrap/registry.rs).
Effect-free registration is a rule for trusted registrar code; the registry
cannot prove that arbitrary Rust code has no effects.

### Runtime dispatch and errors

[`Bridge::dispatch`](forge-core/src/bridge/dispatch.rs) performs these steps in
order: look up the header's exact route/version, run admission, compare the
payload kind, invoke the handler, and copy request/correlation metadata into
the response. It returns `DispatchError::UnknownRoute`, `Admission`,
`PayloadMismatch`, or `Handler` as appropriate. A payload mismatch is rejected;
the payload does not choose a different route.

Routing tokens are nonempty, at most 256 UTF-8 bytes, and contain no whitespace
or control characters; versions must be nonzero. Headers contain no asserted
identity. The host supplies its verified context separately. These checks are
defined in [ingress/header.rs](forge-core/src/ingress/header.rs).

`AuthenticatedBoundary` bounds an issued context by the requested call budget,
configured maximum, and verified identity expiry. `RoutePolicy` denies absent
or expired grants. Its discovery flag controls visibility, not whether an
otherwise granted route is callable. See
[access/boundary.rs](forge-core/src/access/boundary.rs) and
[access/policy.rs](forge-core/src/access/policy.rs).

Command descriptors are explicit metadata, not reflection over a task's input.
Validation checks names, help, type labels, and duplicates; it does not parse or
apply argument defaults, register routes, or grant access. The bridge is
synchronous and its erased handlers lack `Send`/`Sync` bounds. It provides no
automatic retries, execution deadline enforcement, rollback, or durable acceptance.

## `forge-foundation`: shared providers and environment wiring

Foundation builds an object-safe shared-instance API on the core contracts.
`Provide<T>::provide()` returns `Result<Arc<T>, FoundationError>` and the trait
requires `Send + Sync`. `ProviderRef<T>` is `Arc<dyn Provide<T>>`, allowing a
consumer to acquire a collaborator without selecting its lifecycle itself.

| API | Implemented behavior |
| --- | --- |
| `SingletonProvider` | Constructs eagerly with `from_factory`; subsequent acquisitions clone one stored `Arc`. |
| `LazySingletonProvider` | Defers construction until acquisition, stores the first successful instance, and retries after a failed creation. |
| `TransientProvider` | Calls its configured factory for each acquisition and returns that factory's `Arc`. |
| `AssistedFactory` / `AssistedProvider` | Adds runtime arguments through `create_with(args)` / `get(args)`, with other dependencies captured by the factory. |
| `EnvBuilder` / `FrozenEnv` / `Assemble` | Validates declared environment bindings, then supplies an explicit construction entry point. |
| `Slot` | Holds a bound provider, an explicitly supplied default provider, or an unbound port name. |
| `Decorator` / `Decorated` / `CallLog` | Decorates factory-created instances by composition and provides an atomic call counter for observation. |

The eager, lazy, and transient providers also implement core `InstanceProvider`
with an `Arc<T>` lease. `AssistedProvider` exposes `get(args)` separately; it does
not implement `Provide` or `InstanceProvider`. Core `Singleton` lends its owned
value, while foundation's providers return shared ownership. See
[lifecycle](forge-foundation/src/lifecycle/mod.rs).

There are three important limits to preserve when using these APIs:

- **Lazy creation is not exactly once under contention.** Racing initial
  acquisitions may both run the factory; successful callers receive the stored
  instance. A failed attempt returns its error. An effectful factory must account
  for that behavior. See [lazy.rs](forge-foundation/src/lifecycle/lazy.rs).
- **Environment declarations are not object wiring.** `EnvBuilder::stage`
  records binding metadata and unit recipes, not the actual provider objects.
  `Assemble` code still constructs and injects collaborators. Missing required
  bindings fail freeze only when declared as requirements. See
  [env/container.rs](forge-foundation/src/env/container.rs).
- **Defaults and error conversion are explicit.** `Slot::defaulted` needs a
  supplied default provider; it does not synthesize an empty implementation.
  An unbound slot reports `FoundationError::Unbound`. Factory errors become
  display text in `FoundationError::Create`; core factories retain their own
  associated error types. See [slot/binding.rs](forge-foundation/src/slot/binding.rs)
  and [error.rs](forge-foundation/src/error.rs).

## `forge-clients`: feature selection and concrete I/O

There are two independent choices: Cargo features determine which modules
compile, and startup configuration determines which compiled clients are
enabled. [Cargo defaults are empty](forge-clients/Cargo.toml).
`FacadeConfig::empty()` and its default configuration enable no clients.

The generated facade exposes `FacadeConfig`, `FacadeFactory`, `FacadeProvider`,
and `Clients`. `register(config)` validates configuration and advertises the
facade binding plus only the configured capability bindings. After the startup
plan freezes, `Factory::create()` assembles the selected clients. A compiled but
omitted capability returns `FacadeError::DisabledClient` through its accessor.
Other facade failures distinguish configuration, registration, and construction.

`boot::CoreMode` selects a production core, an in-memory core, or a spy around
one of those cores. Memory variants require tests or `test-doubles`; a spy around
a production core remains available without that feature. Git and command-family
configurations also carry their own typed policy. This selection belongs to
startup; a runtime request does not
choose an implementation. The generated source comes from
[boot_facade.yaml](forge-clients/resources/boot_facade.yaml),
[boot_config.tmpl](forge-clients/templates/boot_config.tmpl), and
[boot_provider.tmpl](forge-clients/templates/boot_provider.tmpl).

`FacadeProvider` implements `InstanceProvider<Arc<Clients>>` and wraps a shared
bundle. Cloning the provider shares that bundle. Calling `FacadeFactory::create`
again creates another bundle, although supplied handles and memory backends may
still share state. A Git or command-family configuration selects its own process
backend; it does not require a separate `.with_process(...)` selection. See
[boot/provider.rs](forge-clients/src/boot/provider.rs).

### Available capability families

| Feature or family | Public API and behavior |
| --- | --- |
| [`node`](forge-clients/src/node/mod.rs) | `NodeConfig`, `NodeOps`, `NodeRequest`/`NodeResponse`: configured node identity, compile target, and client status. |
| [`disk`](forge-clients/src/disk/mod.rs) | `DiskConfig`, `DiskOps`, typed requests/responses: filesystem inspection and navigation with a per-client current directory. |
| [`fs`](forge-clients/src/fs/mod.rs) | `FsOps`, typed filesystem requests/results: reads, writes, removal, copying, walking, and specialized publication/transfer operations. |
| [`process`](forge-clients/src/process/mod.rs) | Typed argv, cwd, environment, stdin, output capture, timeout, credentials, and teardown policies over a process I/O boundary. |
| `process-streaming` | Stateful process sessions for stdin and output events; implies `process`. The facade accessor is `process_session()`. |
| [`git`](forge-clients/src/git/mod.rs) | `GitOps`, `boot::GitConfig`, `GitPolicy`: typed Git operations over a selected process core. Implies `process`. |
| Command families | `cargo`, `make`, `nodejs`, `pg`, `systemd`, `ssh`, `rclone`, `trunk`, `python`, `rustc`, `ip`, `fifo`, `kill`, `gh`, `procps`, `ss`, `gpg`, `apt`, `uname`. Each feature enables its typed client/operations/policy and implies `process`. |
| [`jetstream`](forge-clients/src/jetstream.rs) | `JetStreamSession::connect`, `PullClient`, `AcknowledgeClient`, and typed broker operations; the native driver uses `async-nats` and an internal Tokio runtime. |
| [`cloudflare-access`](forge-clients/src/access/mod.rs) | `AccessVerifier`, `AccessPrincipal`, `ASSERTION_HEADER`: Access token verification, explicit policy configuration, and startup loading helpers. |
| `test-doubles` | Enables memory/scripted implementations for downstream tests. Production spies remain available without it. |

`jetstream` and `cloudflare-access` are feature modules outside the generated
`FacadeConfig` bundle. They do not have `with_jetstream` or `with_access` facade
configuration methods. Their own module APIs define construction and use.
JetStream deliveries require explicit acknowledgment; acknowledgment operations
check that the delivery belongs to the same session.

The [`pg` family](forge-clients/src/pg/helpers.rs) wraps the `psql`, `initdb`,
and `pg_ctl` executables using types such as `PgConnection`, `PsqlOptions`, and
`PsqlInput`. The application store/session adapter lives separately in
[`runtime/forge-postgres`](../runtime/forge-postgres/src/lib.rs).

Minimal node composition, in a consumer enabling `forge-clients` feature `node`
and depending on `forge-core`:

```rust
use forge_clients::boot::{register, CoreMode, FacadeConfig};
use forge_clients::node::NodeConfig;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = FacadeConfig::empty().with_node(CoreMode::production(
        NodeConfig::Local { id: "example".into() },
    ));
    let plan = Registry::new().register(register(config)?)?.freeze()?;
    let ((), factory) = plan.into_factories();
    let clients = factory.create()?;
    let info = clients.node()?.info()?;
    assert_eq!(info.id, "example");
    Ok(())
}
```

The [boot conformance tests](forge-clients/tests/boot_conformance.rs) exercise
registration, missing capabilities, dependency ordering, and real facade calls
over memory and spy cores. The [local application](../interfaces/forge-local/src/application.rs)
shows production selection and extraction of raw typed node/disk handles for
injection.

### I/O and policy boundaries

Spies observe calls to a wrapped implementation; selecting a spy around a
production core still performs production I/O. Use a memory core when that is
the intended behavior. `SpyIoClient`, `SpyRecorder`, and capability-specific spy
types expose recorded requests and outcomes; their contracts are in
[spy.rs](forge-clients/src/spy.rs). The generic recorder retains an unbounded
in-memory log without automatic redaction or retention rules, so callers own
its lifetime and clearing policy.

Process resource bounds depend on the selected configuration and request. The
default process configuration denies an explicitly unbounded timeout, but does
not impose a global maximum timeout or capture-byte ceiling. Applications must
supply appropriate policies; enabling `process` alone does not establish those
bounds. See [process/types.rs](forge-clients/src/process/types.rs).

The disk client's initial directory is navigation state, not a filesystem
sandbox. `fs` is a separate capability with its own optional root checks and
specialized transfer rules. Native process/filesystem behavior also has Unix
conditions; a feature compiling is not evidence that the corresponding OS tool,
credentials, or service exists. Token-verifier loading and broker construction
can perform startup I/O through their own APIs.

## `forge-template`: bounded rendering and startup integration

`Value`, `Schema`, and `Field` describe template data and its expected shape.
`Template` parses reusable source; `render` and `render_with_methods` provide
one-shot rendering. `MethodRegistry` adds explicitly trusted method extensions.
Rendering returns a `String` or a typed `TemplateError`.

| Entry point | Inputs and result |
| --- | --- |
| `Template::parse(source)` / `parse_with_limits(source, limits)` | Parses source into a reusable immutable template using default or supplied limits. |
| `Template::render(&value, &schema)` | Validates schema/data, checks known expressions, and renders using built-in methods. |
| `Template::render_with_methods(&value, &schema, &methods)` | Uses the supplied method registry for rendering. |
| `render(source, &value, &schema)` / `render_with_methods(...)` | One-shot parse/render convenience functions. |
| `MethodRegistry::new()` / `empty()` | Starts with the built-in methods or with no methods; `register` and `register_with_args` add callbacks. |

The language is a small Mustache-like subset with escaped/raw interpolation,
sections, lookup, and supported method expressions. It is not a promise of full
Mustache compatibility. Template value trees are rendering data, while
application commands continue to use their own typed inputs. The engine has no
built-in I/O; custom methods are trusted Rust callbacks and can have effects.
See [engine](forge-template/src/engine/mod.rs),
[method registration](forge-template/src/methods/registry.rs), and
[method documentation](forge-template/METHODS.md).

Ordinary interpolation HTML-escapes scalar values; raw tags bypass escaping.
Use explicit `rust_str()` and `rust_ident()` methods for Rust generation.
HTML escaping is not shell, SQL, or URL encoding. A failed render returns no
partial document, but does not undo effects performed by a custom callback.

[`Limits`](forge-template/src/model/limits.rs) bounds source size, depth, node
counts, data size, traversal work, and output. Defaults are 1 MiB each for source,
data, and output; depth 32; 10,000 nodes; and 100,000 steps. Node/data budgets
apply to the specific schema/data/syntax categories described by the type.
Zero values or values beyond the implementation's caps are rejected. These
budgets do not bound arbitrary callback work, caller allocations, or wall time.

The always-public [`assembly`](forge-template/src/assembly/mod.rs) API exposes
`RenderConfig`, `RenderFactory`, `Renderer`, `AssemblyError`, and
`register_renderer`. Registration validates configuration and stages a factory;
template parsing and renderer creation occur after freeze when the factory is
called. `RenderConfig::Embedded` holds static source and `Inline` owns a string;
both carry the schema and limits. Each factory creation parses a fresh template,
while the schema and method registry are shared. `Renderer::render(&Value)` uses
that configuration. A transient renderer can still share state captured by
callbacks. Composition chooses the provider scope and routes. A normal consumer is
[`forge-ui-web` asset generation](../ui/forge-ui-web/src/generate/assets.rs).

The `cli` feature gates the `cli` module and `forge-template` binary. It is an
empty marker feature and adds no dependency; `forge-core` is already the normal
dependency. The [CLI contract](forge-template/CLI.md) describes its typed
commands and data input format. `cli::run` accepts OS-string arguments and returns
an exit code. The commands are `render`, `methods`, and `help`; rendering selects
`--template` or `--template-file` and flat typed bindings such as `--text` and
`--int`. This CLI does not expose nested/list data, JSON/schema-file input, or
custom-method plugins. For working Rust compositions, see
[registered_render](forge-template/examples/registered_render.rs) and
[method_extensions](forge-template/examples/method_extensions.rs).

## `forge-macros`: compile-time generation

`render_template!` accepts exactly three string literals: the YAML data path,
template path, and schema path. It reads and decodes those inputs, validates and
renders through `forge-template`, and parses the rendered result as Rust tokens
and a complete `syn::File`. The output is Rust items, rather than arbitrary
expression substitution; normal compilation still checks names and types.
Invalid arguments, missing input, schema violations, and invalid Rust
produce compilation errors. See
[the expansion pipeline](forge-macros/src/expand/pipeline.rs) and
[compile-failure fixtures](forge-macros/tests/compile_fail.rs).

Path resolution starts from the invoking package's nearest Cargo workspace.
When that workspace is a declared peer in the parent's `workspaces.yaml`, paths
resolve from the shared `src/rust` root. An independent nested workspace keeps
its own root. Paths are not universally relative to the repository root or the
current shell directory. The exact rule is in
[expand/workspace.rs](forge-macros/src/expand/workspace.rs).

For example, the existing compile fixture uses:

```rust
forge_macros::render_template!(
    "kernel/forge-macros/tests/fixtures/data.yaml",
    "kernel/forge-macros/tests/fixtures/template.tmpl",
    "kernel/forge-macros/tests/fixtures/schema.yaml"
);
```

Generated `include_bytes!` declarations track the input files and any discovered
workspace index so changes participate in compiler dependency tracking. The
macro supplies source-generation mechanics; the owning capability supplies the
data, schema, and template. File reading and YAML decoding precede the renderer's
limits, which do not bound the complete compiler-side input pipeline. Real uses include the
[client facade](forge-clients/src/lib.rs) and
[IDE command catalog](../ide/forge-ide/src/task/cli/bridge.rs).

## Build, examples, and verification

Run these commands from the repository root with the pinned Rust toolchain.
`--locked` preserves this workspace's dependency resolution. Optional client
features are not exercised by a default-feature workspace test run.

```bash
# Default-feature tests for all five packages.
cargo test --manifest-path src/rust/kernel/Cargo.toml --workspace --locked

# Contracts, routing, registration, and foundation lifecycles.
cargo test --manifest-path src/rust/kernel/Cargo.toml --locked \
  -p forge-core -p forge-foundation

# Typed client startup, memory/spy substitution, and local process probe.
cargo test --manifest-path src/rust/kernel/Cargo.toml --locked \
  -p forge-clients --test boot_conformance \
  --features process,process-streaming,git,disk,fs,node,test-doubles

# Renderer CLI paths in addition to its normal library surface.
cargo test --manifest-path src/rust/kernel/Cargo.toml --locked \
  -p forge-template --features cli

# Existing executable examples.
cargo run --manifest-path src/rust/kernel/Cargo.toml --locked \
  -p forge-core --example in_process
cargo run --manifest-path src/rust/kernel/Cargo.toml --locked \
  -p forge-template --example registered_render
```

Useful test entry points for reviewing changes:

| Concern | Existing evidence in source |
| --- | --- |
| Rejection before handler/client effects | [Core task bindings](forge-core/tests/task_binding.rs) and [dispatch tests](forge-core/src/bridge/tests/dispatch.rs). |
| Atomic registration and dependency-order validation | [Bootstrap tests](forge-core/src/bootstrap/tests/registration.rs). |
| Provider identity, lazy failure, and transient creation | [Foundation lifecycle tests](forge-foundation/src/lifecycle/tests/providers.rs). |
| Enabled-client bindings and interchangeable cores | [Client boot conformance](forge-clients/tests/boot_conformance.rs) and [tool-family conformance](forge-clients/tests/tool_families_conformance.rs). |
| Rendering/schema limits and method extensions | [Rendering tests](forge-template/tests/rendering.rs), [method tests](forge-template/tests/methods.rs), and [consumer contract](forge-template/tests/consumer_contract.rs). |
| Generated behavior and rejected macro inputs | [Rendered fixture](forge-macros/tests/render_fixture.rs) and [compile failures](forge-macros/tests/compile_fail.rs). |

These are verification entry points, not a claim that all feature combinations,
native tools, or live services have been exercised. For a changed capability,
select its declared features and relevant tests, then verify the consuming
workspace's actual composition path.
