# Runtime workspace

The runtime set supplies work admission, workflow transitions, native execution,
publication, provider usage accounting and durable PostgreSQL adapters. It also
contains a small independent durable-job capability. The host selects and
constructs implementations; the runtime contracts do not themselves establish
a deployed service or authorize a caller.

Reviewed against [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
This is a source overview based on manifests, public exports and selected
implementation paths, not an exhaustive audit of every workflow or SQL binding.

## Packages and dependencies

| Package | Responsibility | Normal Forge dependencies |
| --- | --- | --- |
| [forge-jobs](forge-jobs/src/lib.rs) | Independent bounded durable sum jobs and supervised worker | forge-core |
| [forge-usage](forge-usage/src/lib.rs) | Provider metadata, usage validation, collection and read/refresh contracts | forge-core |
| [forge-work](forge-work/src/lib.rs) | Work lifecycle, workflow policy, event-store kernel, optional native worker and publication | forge-core, forge-macros, forge-ci-common; optional forge-clients and forge-usage |
| [forge-postgres](forge-postgres/src/lib.rs) | PostgreSQL implementation of runtime stores, sessions, transactions, proxy and relay | forge-core, forge-macros, forge-ci-common, forge-clients, forge-work (publication), forge-usage |

The dependency direction is from the PostgreSQL adapter to consumer-owned work
and usage contracts, not the reverse. Worker and publication are modules of
forge-work, not independent packages. The event-store kernel in forge-work is
distinct from the peer kernel workspace.

## Feature selection

| Package | Features |
| --- | --- |
| forge-jobs | test-doubles |
| forge-usage | test-doubles |
| forge-work | test-doubles; worker (native clients, usage, Unix support); publication (includes worker and additional parsing dependencies) |
| forge-postgres | pg-fixture; test-support (includes pg-fixture); test-doubles; jetstream (broker client and signal handling) |

No package declares a nonempty default feature set. Building the whole
workspace can nevertheless enable forge-work publication through
forge-postgres's normal dependency. See the individual Cargo.toml files.

## forge-jobs: bounded durable jobs

This is not the coding workflow engine or an arbitrary command executor.
Its [domain](forge-jobs/src/jobs/types.rs) defines Work::Sum { through },
accepting 1 through 1,000,000 and computing the inclusive integer sum.
JobId is store-local; Owner::new validates a 1–64 byte ASCII token.
The host must establish owner identity before building trusted context.

| Public API | Responsibility |
| --- | --- |
| Command, Kind, Reply, Receipt | Typed submit, status and cancel conversation |
| State, Status, Claim, JobId, Owner | Job state, attempt and ownership |
| JobStore, JobError | Store contract and typed failures |
| bridge, authenticated_bridge | Typed command routing |
| FileStore, StoreConfig, StoreFactory, register_store | File-backed store construction |
| register_private_store | Unix-specific private store registration |
| Worker, WorkerConfig, WorkerFactory, WorkerRecipe, register_worker | Supervised execution composition |

States include Queued, Running, Succeeded with result, Failed and Cancelled.
The file-backed store and worker are separate modules; a job receipt is not
a Forge coding-task receipt. See [store](forge-jobs/src/store/mod.rs) and
[worker](forge-jobs/src/worker/mod.rs).

## forge-usage: accounting and metadata

This crate obtains allowance only through pinned native metadata channels.
It does not generate model output, log in, scrape provider pages or silently
fall back to another provider.

| Module | Public surface |
| --- | --- |
| [api](forge-usage/src/api.rs) | UsageDestination, UsageCommand, handles, destination, decode |
| [provider](forge-usage/src/provider.rs) | UsageProvider, UsageProviderFactory, UsageProviderConfig, MuseReader, UsageClock; Codex, Antigravity, Grok, Muse and unavailable provider implementations |
| [collector](forge-usage/src/collector.rs) | UsageCollector, UsageCollectorFactory, UsagePollStore, CollectorClock, read_hmac_key |
| [store](forge-usage/src/store.rs) | UsageStorePort, UsageReadStore, UsageStore, UsageConfig, snapshot and attempt validators, refresh outcome and row types |
| types | Strict usage DTOs and validation |
| rpc, muse_process | Injected provider process boundaries |
| boot, diagnostics | Composition and quota diagnostics |

The usage API recognizes ide.usage.overview, ide.usage.detail and
ide.usage.refresh. Overview selects a project; detail also selects an agent
profile; refresh optionally selects a profile. decode checks request
correlation, route-specific kind and exact fields. The module declares an
8192-byte request limit; host framing must enforce it. Prefix matching via
handles is not proof of a recognized destination or authorization.

UsageStore assembles validated snapshots and attempt rollups over an injected
store port. Refresh coalescing is part of the store contract; refresh admission
does not itself imply that provider metadata has been collected. PostgreSQL
implements the SQL side. See the [package README](forge-usage/README.md).

## forge-work: admission and workflow contracts

The base package owns work requests, responses, actors, categories, event
types, policy identities, catalog and workflow transitions.

| API | Contract |
| --- | --- |
| WorkCatalog, register_catalog, WorkCatalogFactory | Catalog selection and construction |
| [WorkAdmissionPort](forge-work/src/port_admission.rs) | submit, cancel, accept, resume, control/submit replay and policy identity/drift |
| [WorkDecisionPort](forge-work/src/port_decision.rs) | plan_decide, review_decide, handoff_author, repair, publication_retry, external override and review recovery |
| [WorkReadPort](forge-work/src/port_read.rs) | get, list_tasks, events, result, cicd_stage_log and bounded stage-log request |
| [work_bridge](forge-work/src/work_service.rs), WorkBridge, WorkAdmissionPolicy | Register read/admission/decision routes and freeze typed dispatch |
| WorkPayload, WorkKind, WorkCategory, WorkContext, WorkResponse | Typed routing and host context |
| TaskSummary, TaskView, ControlOutcome, PolicyIdentity, WorkError | Read projections and lifecycle outcomes |

Admission and decision ports require idempotent lifecycle writers whose
receipt, event and task change commit together. Expected revisions and
idempotency keys fence decision operations. The default replay methods
return no replay for legacy adapters; this does not establish replay support
for every implementation.

WorkAdmissionPolicy checks only admission_open in the host context.
It is not a complete authentication or authorization policy. Payload
invariants and project/owner authority must be enforced in the appropriate
handlers and ports.

The stage-log request default accepts only the legacy 32,768-byte bound;
smaller valid bounds return unavailable unless the adapter implements the
new method. Invalid bounds are rejected.

### Workflow and event-store kernel

The public modules group policy and state transitions around workflow,
workflow_tx, workflow_transition, workflow_continuation, workflow_feedback,
pinned_recipe, plan_lineage, retry_policy, recovery_contract, owner_control,
external_workflow, external_tx and related external/review modules.
These are separate from the native worker and publication feature modules.

The [kernel](forge-work/src/kernel/mod.rs) exposes:

- evaluate_start and evaluate_transition, StartOrchestrationCommand,
  TransitionCommand and TransitionAction for FSM evaluation.
- KernelStoreRequest, KernelStoreResponse, ClaimSpec and CommittedEvent
  for the store boundary.
- OrchestrationHead, OrchestrationStatus, SubEventRecord, ArtifactBlob,
  OutboxRecord, OutboxWakeup and related domain types.
- MemoryKernelStore for in-memory execution.
- KernelOutboxAdapter and validate_outbox_delivery for relay contracts.
- Coding and review bridge builders for claims, starts, checkpoints,
  publication, cancellation, acceptance and review decisions.

The kernel's event and outbox contracts do not themselves establish a live
broker subscription or a committed PostgreSQL transaction.

### Native worker feature

The [worker module](forge-work/worker/src/mod.rs) exposes configuration,
leases, attempt manifests, stop proofs, workspace leases, execution outcomes
and native delivery context. It contains runner, process, supervisor,
workspace_sync, workspace_provider, sessions, provider_auth, review_worker,
gpu, quota and usage_composition modules.

| Port | Responsibility |
| --- | --- |
| [WorkerStorePort](forge-work/worker/src/ports_store.rs) | Advertise, claim, renew, checkpoint, progress, result append and publication |
| WorkDeliveryPort | Optional broker-assisted claim; returned lease already committed through database admission |
| [WorkspacePort](forge-work/worker/src/ports_runtime.rs) | Prepare, acquire, inspect and explicitly release workspaces |
| RunnerPort | Run a supervised provider invocation with callbacks and stop flag |
| SupervisorPort | Supervised argv, sandbox capability, stop and stop proof |
| GitRunner, SessionPort | Injected Git operations and provider session selection |

Workspace release is explicit and fallible. A broker message is not a lease;
the durable admission boundary still determines whether execution may proceed.
Provider CLI execution is distinct from verification and publication.

### Publication feature

The [publication module](forge-work/publication/src/mod.rs) includes artifact
identity, CI contracts, verification, native CI proofs, merge, hosted checks,
post-merge, delivery repair, external delivery and trusted delivery modules.

[delivery_stores](forge-work/publication/src/delivery_stores.rs) defines
MergeStorePort and other delivery ports implemented by the PostgreSQL
reconciler adapter. MergeStorePort separates claim, renewal, intent,
observed-base fencing, finish and failure handling. Lease generations must
fit a positive signed 32-bit counter. RequireLease is an explicit callback
for checking authority before effects.

Publication consumers must distinguish an intent, observed remote state,
verification evidence and a committed outcome. A successful local build
or queue admission is not proof of a published merge or activated release.
The shared CI policy and receipt contracts live in the peer CI workspace.

## forge-postgres: durable adapters and composition

The package provides a synchronous facade over tokio-postgres. Rust stores
use the SQL APIs directly rather than routing through forge-pg-proxy.
The source layout separates boot, task, manager, dao, io_client and util;
the crate root re-exports selected adapters and compatibility paths.

| Public API / family | Responsibility |
| --- | --- |
| PgConfig, DatabaseSession (PgSession alias), PgSessionFactory, AdapterError, Tx | Configuration, session and transaction surfaces |
| PgWorkStore, ReviewPolicy | Work store and review policy |
| WorkerApi, ReconcilerApi, Claim, RecoveryLease, PublishReceipt, PublishResult | Worker and recovery SQL interfaces |
| PgKernelStore, PgKernelOutbox | Durable event-store kernel and outbox |
| PgGuardianStore, PgDefectDlqStore, AgentBranch, AgentBranchUpsert | Branch state and defect ledger adapters |
| work_admission, work_decision, work_read, workspace_store | Work lifecycle strategy families |
| delivery_repair_adapter, delivery_workers_adapter, external_delivery_adapter, publication_store_adapter | Publication and delivery implementations |
| review_store, usage_store_adapter, worker_adapter, gpu_adapter | Review, usage, execution and GPU stores |
| proxy | PostgreSQL proxy task surface |

### Startup and session ownership

[boot](forge-postgres/src/boot/mod.rs) exposes register, register_with,
register_with_facade and typed factories for work, worker, publication,
delivery, usage, review, GPU, proxy and proof filesystem capabilities.
Separate registrars include register_admin, register_crud, register_worker,
register_reconciler, register_workspace_store, register_workspace_supervisor,
register_kernel_store and register_kernel_outbox.

[DatabaseSessionFactory](forge-postgres/src/boot/session.rs) stages native
transport without contacting the database. new selects the normal runtime
schema admission wrapper and enables kernel dual-write. with_transport
wraps the selected transport in runtime admission; with_provider accepts
an explicit provider and defaults dual-write off. These paths are not
interchangeable security guarantees.

Factory::create acquires a session; StatementProvider and TransactionClient
also acquire through the selected role-scoped provider. TransactionClient
executes the supplied transaction body on the acquired session.
open_session uses the normal boot recipe. Composition must preserve role
identity and session ownership rather than introduce a second uncontrolled
connection path.

Runner, worker and publication composition are public boot modules.
Workspace proxy construction has explicit variants for publication and
verification dependencies. Test doubles and fixture features expose
additional seams; they are not evidence of real PostgreSQL locking,
transaction durability or broker delivery.

### Executables

| Package | Binary | Required feature |
| --- | --- | --- |
| forge-postgres | forge-pg-proxy | none |
| forge-postgres | forge-event-relay | jetstream |
| forge-work | forge-attempt-checks | worker |
| forge-work | forge-build-info | worker |
| forge-work | forge-report-progress | worker |
| forge-work | forge-workspace-job | worker |

## Integration and verification

A typical coding lifecycle connects host-authenticated work admission,
durable task/event persistence, worker claim and workspace acquisition,
supervised execution, result/stop evidence, verification and publication.
Each handoff requires its own identity and authority checks. The exact
transition graph depends on the selected workflow and policy; this overview
does not assert that every possible handoff is deployed.

Run from the repository root:

```bash
cargo test --manifest-path src/rust/runtime/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/runtime/Cargo.toml --locked -p forge-jobs
cargo test --manifest-path src/rust/runtime/Cargo.toml --locked -p forge-usage
cargo test --manifest-path src/rust/runtime/Cargo.toml --locked -p forge-work --features worker --test offline_batch7c_worker_public
cargo test --manifest-path src/rust/runtime/Cargo.toml --locked -p forge-work --features publication --test exact_tree_merge --test native_pass_proof --test post_merge_recovery
cargo test --manifest-path src/rust/runtime/Cargo.toml --locked -p forge-postgres --features test-doubles --lib
```

The named worker/publication targets are declared in forge-work/Cargo.toml.
Real PostgreSQL fixtures require their designated environment and fixture
features; real JetStream, protected verifier, Git publication and K3s
activation require separate matching evidence. These commands are verification
entry points, not executed test receipts.
