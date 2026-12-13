# forge-postgres module blueprint

> Historical refactoring blueprint and reference for the completion records. Current PostgreSQL boundaries are documented with the runtime workspace. [Current reference](../../src/rust/runtime/README.md#forge-postgres-durable-adapters-and-composition)

Organizational notes on the `forge-postgres` crate
(`src/rust/runtime/forge-postgres`), reviewed at HEAD
`8c0051303ee4e6332c1f3be9c781652d894f560d` (read from
`.git/HEAD` → `refs/heads/muse-work`, without running git).
These notes are the blueprint for every other boot-managed crate in
this repo and the foundation for a future "forge managed crate" skill.

Scope and method: every directory under
`src/rust/runtime/forge-postgres/src/` is covered individually below
(41 directories, including the `src/` root and `src/bin/`).
Evidence is the crate's own `lib.rs`/`mod.rs` doc comments, module
declarations, and sampled leaf files; file/line citations refer to
the reviewed HEAD. No source file was modified for this review.

Crate shape in one paragraph: `forge-postgres` is a synchronous
facade over `tokio-postgres` (see `Cargo.toml:7`) that implements
Forge store ports owned by `forge-work`, `forge-work-worker`,
`forge-work-publication`, `forge-usage`, and `forge-ci-common`
(`src/boot/mod.rs:3-7`). It is *boot-managed*: the host selects it
through typed configuration, `boot/` composes and registers its
factories, and the rest of the crate is layered
`io_client` (native client contracts) → `dao` (SQL binding) →
`manager` (pure strategy/policy) → `task` (typed commands),
with `util/` for shared validation.

## 1. Directory-by-directory notes

### 1.1 `src/` (crate root, `lib.rs`)

- Responsibility: crate facade. Declares the six top-level modules
  and flattens their public surface into short root paths
  (`src/lib.rs:3-8`, re-exports at `:10-59`).
- Belongs: `mod` declarations, `pub use` re-exports, the crate doc
  comment (`:1`). Feature-gated re-exports (`#[cfg(feature =
  "jetstream")]`, `:11-12`; `pg-fixture`, `:22-23`) also belong here.
- Does not belong: any type, function, or constant of its own;
  business logic; SQL; configuration defaults.
- Notable files: `lib.rs` only (plus `bin/`, §1.2). Root re-exports
  deliberately alias: `PgSession` for `dao::DatabaseSession`
  (`:48-49`), `gpu_adapter` for `manager::strategies::gpu_store`
  (`:40`).
- Neighbors: parent of all six top-level modules; its re-export
  chains depend on `boot::compatibility` (`:10`) staying stable.

### 1.2 `src/bin/`

- Responsibility: process entry points only. Two binaries declared
  in `Cargo.toml:18-21` and `:48-50`: `forge-event-relay`
  (jetstream-gated) and `forge-pg-proxy`.
- Belongs: argument parsing and exit-code mapping, e.g.
  `forge-pg-proxy.rs:3-13` validates `--config <path>` and calls
  `forge_postgres::proxy::service::run`.
- Does not belong: any reusable logic; that lives in `task/proxy/`
  (§1.34) and is reached through the library facade.
- Neighbors: consumes `lib.rs` facade; owns no modules.

### 1.3 `src/boot/`

- Responsibility: composition root. "Unifies `registrar.rs` and
  `proxy/store.rs`, provides all upstream store bindings … exposes
  `Factory` impls for every store adapter, wraps proof/candidate
  filesystem reads behind `ProofFsRequest` `IoClient`, and exports
  in-memory doubles under `boot::memory`" (`src/boot/mod.rs:1-8`).
  Registration entry points and binding constants are re-exported
  at `:40-48` (`register`, `Factories`, `*_BINDING`, `GROUP_ID`).
- Belongs: factory/registrar wiring, composition helpers
  (`worker_composition`, `publication_composition`,
  `runner_composition/`, `task_delivery`, `schema_sessions`),
  session opening (`session.rs`, re-exported `:55`), feature-gated
  jetstream composition (`:74-77`), and `config.rs` — the typed
  `PgConfig` with validation (`src/boot/config.rs:6-24,42`).
- Does not belong: SQL statements (that is `dao/`), pure policy
  (`manager/`), or wire contracts (`io_client/`). `boot/` may
  *select* implementations; it must not *be* one.
- Notable files: `registration.rs` (the `register*` family),
  `config.rs` (`PgConfig`, re-exported at crate root as
  `crate::config::PgConfig`, `src/lib.rs:47`), `memory.rs`
  (in-memory doubles), `memory_session.rs` (session-level scripted
  double, see below), `compatibility/` (§1.4).
- `memory_session.rs`: lives at `src/boot/memory_session.rs`,
  alongside `memory.rs` in `src/boot/`; attached as
  `boot::memory::memory_session` by `#[path]` from
  `src/boot/memory.rs:3-5` under
  `#[cfg(any(test, feature = "test-doubles"))]` and re-exported
  through `boot::memory` (`src/boot/memory.rs:8-11`). It holds
  `ScriptedSessionProvider`
  (`src/boot/memory_session.rs:393-398,714,729,744`), the crate's
  session-level scripted double: a deterministic, thread-safe
  in-memory `SessionProvider` / `StatementProvider` /
  `TransactionClient` backed by `DatabaseRow::fixture`, with
  queued `ScriptedReply` outcomes, SQL-substring matchers,
  `FixtureRow` builders, and `RecordedStatement` capture
  (`:1-2,22-28,319-326`). It differs from
  `io_client/strategies/scripted.rs` (`ScriptedCrudClient`, §1.15)
  in layer and contract: `ScriptedSessionProvider` scripts raw
  statements and transactions below the DAO layer and yields
  `StatementResult` / `DatabaseRow`, while the crate-private
  `ScriptedCrudClient`
  (`src/io_client/strategies/scripted.rs:12,23-26`) is an
  `IoClient` double at the CRUD-query layer (`CrudQuery` →
  `Vec<CrudRow>`) that records exact prepared requests. Two
  different scripted doubles at two different layers sharing a
  name shape — see D8 in §4.
- Neighbors: sits above `dao/`, `manager/`, `io_client/`; it is
  the only top-level module allowed to know all of them. The host
  (runner/proxy binaries, Helm `FORGE_ROLE` selection) talks to
  `boot/` and the `lib.rs` facade, never to `dao/` directly
  (`dao` is a private module, `src/lib.rs:4`).

### 1.4 `src/boot/compatibility/`

- Responsibility: stable public paths for legacy callers. "Public
  paths retained for PostgreSQL session and registrar callers"
  (`src/boot/compatibility/mod.rs:1`).
- Belongs: three shim modules only — `client`, `factory`,
  `registrar` (`:3-5`). The crate root re-exports them as
  `forge_postgres::{client, factory, registrar}` (`src/lib.rs:10`),
  which is how root paths such as `crate::factory::PgSessionFactory`
  (`src/lib.rs:51`) resolve.
- Does not belong: new APIs. New surface goes in the owning module;
  this directory only preserves old paths.
- Neighbors: leaf shim over `boot/` and `io_client/`; any rename
  elsewhere must be absorbed here, not by callers.

### 1.5 `src/boot/runner_composition/`

- Responsibility: host composition for the runner process: "the
  database config for the runner's fixed direct connection, the
  work API service over the Pg ports, its catalog and
  policy-identity ports, the external/native control adapters, the
  coordinator builder … and the usage service"
  (`src/boot/runner_composition/mod.rs:1-6`). Entry points
  `create_work_service` / `create_usage_service` /
  `runner_pg_config` at `:19-22`.
- Belongs: `entrypoints`, `control`, `hooks` submodules (`:18,24,31`)
  and nothing else; recorded host boundaries (direct socket
  connection, retired Python proxy switch) are documented at
  `:8-16` and belong in this doc comment, not in code elsewhere.
- Does not belong: store implementations (composed here, defined in
  `manager/strategies/`), or SQL (`dao/`).
- Neighbors: child of `boot/`; composes `manager/` ports for the
  runner host. Its `tests/` directory is §1.6.
- Audit note: `:25-82` carries large
  `#[cfg(all(test, feature = "test-support"))]` `use` blocks. They
  are still only declarations (see §2), but they make this the
  noisiest `mod.rs` in the crate.

### 1.6 `src/boot/runner_composition/tests/` (test-files only)

- Responsibility: live-PostgreSQL runner integration tests, wired
  by `#[path]` from the parent `mod.rs:84-110`
  (`runner_repair_pg_tests`, `runner_cicd_pg_tests`,
  `runner_list_pg_tests`, `runner_result_pg_tests`, …).
- Belongs: `runner_*.rs` scenario files only. There is no `mod.rs`
  of its own; the parent declares each file explicitly.
- Does not belong: production code, fixtures shared with other
  crates (those live in `io_client/tests/`, §1.17).
- Neighbors: exercises `boot/runner_composition/` end-to-end
  against a real database; gated on `test-support`.

### 1.7 `src/boot/tests/`

- Responsibility: offline registrar/factory checks. "CRUD registrar
  and factory checks" (`src/boot/tests/mod.rs:1`); children
  `composition_offline`, `crud`, `delivery_ci_offline` (`:3-5`).
- Belongs: `#[cfg(test)]`-only tests of registration and factory
  behavior that need no live database.
- Does not belong: production helpers; anything needed at runtime
  moves to `boot/` proper.
- Neighbors: declared as `#[cfg(test)] mod tests` from
  `src/boot/mod.rs:22-23`; complements the live tests in §1.6.

### 1.8 `src/dao/`

- Responsibility: SQL binding layer. "Binds scoped Forge operations
  to PostgreSQL statements" (`src/dao/mod.rs:1`). Owns the session
  handle (`DatabaseSession`, re-exported `:30`), the transaction
  handle `Tx` (`tx.rs`, §1.8 notable), row types (`work_rows`),
  and statement-level DAOs (`admin`, `execute`/`CrudDao`,
  `postfix_ledger`, `repair_receipt`, … at `:3-20`).
- Belongs: prepared statements, parameter binding, row decoding,
  transaction scoping. The canonical handle is `Tx` over an
  injected `StatementClient` (`src/dao/tx.rs:12-15,18-29`) — DAOs
  receive the client; they never open connections.
- Does not belong: authorization/policy decisions (`manager/`),
  connection or session creation (`io_client/strategies/`),
  registration (`boot/`).
- Notable files: `tx.rs` (`Tx`, root-re-exported `src/lib.rs:54`),
  `session.rs` (`DatabaseSession`, `src/lib.rs:48`), `branch.rs`
  (`AgentBranch`, `src/lib.rs:46`), `worker.rs` (large `WorkerApi`
  surface, `src/lib.rs:55-58`), `reconciler.rs` (`src/lib.rs:53`),
  `jetstream_outbox.rs`, `retry_evidence.rs`, `work_read_scope.rs`.
- Neighbors: private at crate root (`mod dao`, `src/lib.rs:4`);
  reached publicly only through `lib.rs` re-exports and through
  `manager/`. Consumes `io_client/` contracts; consumed by
  `manager/` and `boot/`. Subdirectories: `strategies/` (§1.9),
  `projection/` (§1.12), `tests/` (§1.13).

### 1.9 `src/dao/strategies/`

- Responsibility: "Selected PostgreSQL statement-binding
  implementations" (`src/dao/strategies/mod.rs:1`): the `dao`-side
  strategy family, parallel to `manager/strategies/` (§1.19).
- Belongs: exactly the five declared children (`:3-7`):
  `external_adapter` and `workflow_adapter` (public), plus
  crate-private `inference_runs`, `work_repair`, `work_submission`.
- Does not belong: generic DAOs (those stay flat in `dao/`), or
  manager-side policy (the mirror-image tree under `manager/`).
- Neighbors: bridges `dao/` and the `forge-work` transaction ports;
  its two public adapters are root-re-exported (`src/lib.rs:17`).

### 1.10 `src/dao/strategies/workflow_adapter/`

- Responsibility: "The WorkflowTx port over injected transactions"
  (`src/dao/strategies/workflow_adapter/mod.rs:1-5`): rows rendered
  via `to_jsonb`, generic inserts/updates under a column-type
  discipline, bespoke probes transcribed from the Python surface.
- Belongs: transaction internals split by concern — `handle`,
  `factory` (`PgWorkflowTxFactory`, re-exported `:20` and at root
  via `crate::factory`, cf. `src/lib.rs:51`), `sql_binding`,
  `tx_core`, `tx_dispatch`, `tx_mutations`, `tx_plan_lineage`,
  `tx_retry_receipts`, `tx_feedback_followup`, `transition`
  (`:7-18,36`).
- Does not belong: workflow policy (owned by `forge-work` and by
  `manager/strategies/work/`); this directory only binds it to SQL.
- Neighbors: injected with `Tx` (§1.8); sibling
  `external_adapter/` (§1.11) shares its `sql_binding` conventions
  (`bind`, `col_type`, `placeholder`, `Params`, `Ty` — imported
  under `#[cfg(test)]` at `:22-30`). Tests in §1.10a.

### 1.10a `src/dao/strategies/workflow_adapter/tests/` (test-files only)

- Responsibility: binding and transaction tests wired by `#[path]`
  from the parent (`mod.rs:32-48`): `bindings.rs`,
  `transactions.rs`, `workflow_tx_core_offline.rs`,
  `workflow_tx_lineage_offline.rs`.
- Belongs: offline (`*_offline`) and binding tests only; no `mod.rs`.
- Does not belong: production code or shared fixtures.

### 1.11 `src/dao/strategies/external_adapter/`

- Responsibility: "Binds external workflow transactions to
  owner-scoped PostgreSQL statements"
  (`src/dao/strategies/external_adapter/mod.rs:1`).
- Belongs: `scope` (`PgExternalTxFactory`, `scoped_external`,
  re-exported `:4-5`), `attempt_evidence`, `retry_events`, `sql`,
  `tx` (`:7-15`). Owner scoping is the organizing invariant: every
  statement is qualified by the external owner scope.
- Does not belong: internal (non-external) workflow binding — that
  is the sibling `workflow_adapter/` (§1.10).
- Neighbors: root-re-exported at `src/lib.rs:17`; tests in §1.11a
  (`tests/bindings.rs`, `tests/external_tx_offline.rs`,
  parent `mod.rs:18-23`).

### 1.11a `src/dao/strategies/external_adapter/tests/` (test-files only)

- Responsibility: `#[path]`-wired binding/offline tests for §1.11.
- Belongs: test files only; no `mod.rs`, no production code.

### 1.12 `src/dao/projection/`

- Responsibility: "Scoped SQL projections for workflow, review, and
  CI evidence" (`src/dao/projection/mod.rs:1`).
- Belongs: the four crate-private projection modules (`:3-6`):
  `work_projection`, `work_projection_cicd`,
  `work_projection_queries`, `work_projection_review`. Read-only
  SELECT shaping; the first, second, and fourth are re-exported
  crate-internally at `src/lib.rs:14`.
- Does not belong: mutations (those live in `dao/strategies/` or
  flat DAOs), or presentation formatting (caller's concern).
- Neighbors: consumed by `manager/strategies/work/` read paths;
  kept `pub(crate)` so projections cannot leak as public API.

### 1.12a `src/dao/projection/tests/` (test-files only)

- Responsibility: review-projection tests for §1.12. Sole file
  `work_projection_review.rs` ("Review projections and the limits
  on exposed evidence",
  `src/dao/projection/tests/work_projection_review.rs:1`):
  retained-review budget/findings and hosted-exhaustion cases
  against `review_view` / `ReviewBinding`.
- Belongs: test files only; no production code.
- Does not belong: production code or shared fixtures.
- Observation: there is no `mod.rs` of its own, and no wiring for
  it was found from `src/dao/projection/mod.rs`,
  `src/dao/tests/`, or `src/lib.rs`; its only attachment is the
  `#[cfg(test)] #[path]` declaration in the leaf under test
  (`src/dao/projection/work_projection_review.rs:231-233`), so the
  directory is invisible from the parent `mod.rs` tree — an
  apparent lack of wiring at the §1.12 level, unlike the
  parent-wired suites in §1.10a/§1.11a.

### 1.13 `src/dao/tests/`

- Responsibility: "Prepared SQL and parameter tests"
  (`src/dao/tests/mod.rs:1`): `admin`, `admin_transaction`,
  `core_daos_offline`, `prepared`, `sql_redaction` (`:3-8`).
- Belongs: `#[cfg(test)]`-only tests, declared from
  `src/dao/mod.rs:16-17`. The `sql_redaction` child is notable:
  SQL-text hygiene is tested where SQL is written.
- Does not belong: production code; live-database tests (those sit
  beside their composition, e.g. §1.6).
- Neighbors: mirrors `dao/`; sibling test homes are §1.7, §1.17,
  §1.32, §1.36, §1.38.

### 1.14 `src/io_client/`

- Responsibility: native client contracts. "PostgreSQL statement,
  session, and subscription client contracts"
  (`src/io_client/mod.rs:1`). Defines the traits every execution
  strategy implements: `StatementClient`/`StatementProvider`
  (`statements.rs`, re-exported `:34-36`), `SessionClient`/
  `SessionProvider` (`:42`), `TransactionClient` (`:39`), row
  types (`DatabaseRow`, `Column`, `:33`), and the adapter error
  (`error.rs`, §1.14 notable).
- Belongs: trait definitions, request/row value types
  (`request.rs` → `CrudQuery`, `:24`; `admin_request.rs` →
  `AdminQuery`, `:18`), notification contracts (`Wake`,
  `WakeProvider`, `:50`), and `error.rs` — `AdapterError` plus
  SQLSTATE categorization (`src/io_client/error.rs:7-25,58`).
- Does not belong: live socket code (that is `strategies/`, §1.15),
  SQL text for Forge operations (`dao/`), or policy (`manager/`).
- Notable files: `error.rs` (root-re-exported as
  `forge_postgres::AdapterError`, `src/lib.rs:50`), `session.rs`,
  `transactions.rs` (`complete_transaction`/`execute_transaction`,
  `:38`), `held_query.rs`, `proxy_query.rs` (`ProxyQuery`/
  `ProxyRows`, `:55`).
- Neighbors: public at crate root (`pub mod io_client`,
  `src/lib.rs:5`). `dao/` consumes its traits via injection;
  `boot/` selects its strategies. Fixture modules are attached here
  by `#[path]` (`pg_fixture`, `workspace_fixture`,
  `control_fixture`, `:60-70`) — see deviation D4 in §4.

### 1.15 `src/io_client/strategies/`

- Responsibility: "Native execution and test-owned scripted
  execution" (`src/io_client/strategies/mod.rs:1`).
- Belongs: one file per execution strategy — `native`
  (`NativeCrudClient`, `:21`), `admin` (`NativeAdminClient`, `:19`),
  `connection` (`open`, `:20`, root alias `open_native_session`,
  `src/lib.rs:21`), `session`, `transaction`,
  `workflow_transaction` (`NativeTransactionClient`, `:25`),
  `held_query` (`NativeHeldRead`, `:27`), `notifications`
  (`NativeWakeProvider`, `:29`), `proxy_query` (`PgProxyDatabase`,
  `:31`), `proxy_notifications`, `schema_check`, and the
  test-only `scripted` (`ScriptedCrudClient`, `:22-23`).
- Does not belong: Forge-operation SQL (strategies execute
  statements; `dao/` authors them), or strategy *selection*
  (`boot/` decides which strategy a role gets).
- Neighbors: implements §1.14 traits; selected by `boot/`;
  exercised by tests in §1.16. The native/scripted split is the
  crate's I/O-boundary test seam.

### 1.16 `src/io_client/strategies/tests/`

- Responsibility: "Tests for individual native and scripted client
  strategies" (`src/io_client/strategies/tests/mod.rs:1`); single
  child `native` (`:3`).
- Belongs: `#[cfg(test)]`-only strategy tests.
- Does not belong: shared fixtures (see §1.17).

### 1.17 `src/io_client/tests/`

- Responsibility: contract tests and shared scripted fixtures.
  "Prepared query execution contracts"
  (`src/io_client/tests/mod.rs:1`); children `request` and the
  crate-visible `scripted_workflow` (`ScriptedReads`,
  `ScriptedTransactions`, `Step`, re-exported at
  `src/io_client/mod.rs:44-45`).
- Belongs: `#[cfg(test)]` tests plus the fixture *files* the parent
  re-attaches by path: `pg_fixture.rs`, `workspace_fixture.rs`,
  `control_fixture.rs` (see `src/io_client/mod.rs:60-70`). This is
  the one place test data is shared across modules.
- Does not belong: production code. Fixtures are feature-gated
  (`pg-fixture`, `test-doubles`) precisely so they cannot ship in
  the normal build.
- Neighbors: declared `#[cfg(test)]` from `src/io_client/mod.rs:14-15`;
  its scripted fixtures are what let `manager/` and `task/` tests
  run without a database.

### 1.18 `src/manager/`

- Responsibility: pure, configured decision layer. "Configured CRUD
  authorization and pure strategy selection" (`src/manager/mod.rs:1`).
  Owns grants/policy (`AdminGrant`, `CrudGrant`, `ResourcePolicy`,
  `:13-19`), plan types (`AdminPlan`, `CrudPlan`, `:15-16`), the
  orchestrator (`CrudManager`, `:17`), and the work store facade
  (`PgWorkStore`, `ReviewPolicy` via `work_store.rs`, `:21-22`).
- Belongs: authorization checks, plan construction, strategy
  *selection* — decisions that can be unit-tested without a database.
  `PgWorkStore` holds injected state only (transaction DAO, owner
  scope, policy; `src/manager/work_store.rs:45-50`); its port impls
  live in `strategies/work/` (§1.21).
- Does not belong: SQL text (`dao/`), socket I/O (`io_client/`),
  process wiring (`boot/`). A manager file that opens a connection
  is in the wrong layer.
- Notable files: `work_store.rs` (`PgWorkStore`, `ReviewPolicy`;
  root-re-exported `src/lib.rs:52`), `policy.rs`, `orchestrate.rs`,
  `catalog.rs`, `ci_event_store.rs` (public module, `:33`).
- Neighbors: private at crate root (`mod manager`, `src/lib.rs:6`);
  public only via `lib.rs` re-exports (`:24-41,52`). Consumes `dao/`
  handles; composed by `boot/` (notably
  `boot/runner_composition/`, §1.5).

### 1.19 `src/manager/strategies/`

- Responsibility: "Concrete CRUD plan strategies"
  (`src/manager/strategies/mod.rs:1`).
- Belongs: the flat CRUD strategies — `admin`, `delete`, `insert`,
  `read`, `revision_update` (crate-internal, `:16-20`) — plus
  store-level strategies `ci_event_listener`, `ci_event_store`,
  `postfix_ledger` (`PgPostfixLedger`, `:22`), `gpu_store`
  (`DirectGpuStore`, `:28`), `inference_runs`, and the four public
  sub-trees `context`, `delivery`, `work`, `worker` (`:30-33`).
- Does not belong: strategy *selection* policy (parent `manager/`),
  or SQL (each strategy delegates to `dao/`).
- Neighbors: `pub(crate)` from `src/manager/mod.rs:9`; the crate
  root re-exports selected strategies directly (`src/lib.rs:24-41`),
  which is why `forge_postgres::work_admission` etc. resolve.

### 1.20 `src/manager/strategies/tests/`

- Responsibility: "Direct tests of the concrete CRUD strategy
  implementations" (`src/manager/strategies/tests/mod.rs:1`):
  `admin`, `guards`, `ci_event_listener`, `ci_event_store`,
  `postfix_ledger`, `inference_gpu_util_offline` (`:3-10`).
- Belongs: `#[cfg(test)]`-only tests (`src/manager/strategies/mod.rs:13-14`).
- Does not belong: production code or shared fixtures (§1.17).

### 1.21 `src/manager/strategies/work/`

- Responsibility: "Admission, owner control, workflow decisions,
  and workspace strategies" (`src/manager/strategies/work/mod.rs:1`).
  This is where `PgWorkStore`'s `forge-work` port impls live.
- Belongs: one public module per operation family (`:4-22`):
  `work_admission{,_ops,_resume,_submit}`, `work_control{,_policy}`,
  `work_decision{,_plan,_review}` plus `work_decision_more/`
  (§1.23), `work_read{,_cicd,_events,_get,_list,_result}`,
  `work_catalog`, `workspace_store`, and private
  `external_workflow` (`:3`).
- Does not belong: SQL authoring (delegates to `dao/strategies/`
  and `dao/projection/`), or host composition (`boot/`).
- Neighbors: the largest strategy tree; root-re-exported wholesale
  at `src/lib.rs:31-36`. Tests in §1.22; decisions delegate across
  to `dao/strategies/workflow_adapter/` (§1.10).

### 1.22 `src/manager/strategies/work/tests/` (test-files only)

- Responsibility: offline work-strategy tests wired by `#[path]`
  from the parent (`work/mod.rs:24-32`): `work_admission_offline`,
  `work_decision_offline`, `work_read_catalog_offline`, plus
  sibling scenario files (`work_catalog`, `work_read_get`, …).
- Belongs: test files only; no `mod.rs`, no production code.

### 1.23 `src/manager/strategies/work/work_decision_more/`

- Responsibility: "Author handoff, repair, and owner review
  decision strategies" (`work_decision_more/mod.rs:1`): overflow
  sibling of `work_decision` in §1.21.
- Belongs: `handoff`, `repair`, `review_retry` (`:3-5`), re-exported
  crate-internally (`:7-9`, e.g. `handoff_author`, `repair`,
  `BoundAuthority`).
- Does not belong: first-order decisions (those stay in
  `work_decision*` files in §1.21). The `*_more` name is itself a
  deviation marker — see D5 in §4.
- Neighbors: child of §1.21; same `dao/` delegation pattern.

### 1.24 `src/manager/strategies/context/`

- Responsibility: "Worker context, reviewed evidence, and protected
  proof strategies" (`src/manager/strategies/context/mod.rs:1`).
- Belongs: five public modules (`:3-7`): `candidate_source`,
  `context_providers/` (§1.26), `external_context`,
  `model_route_proofs`, `peer_validator`. Root-re-exported at
  `src/lib.rs:24-26`.
- Does not belong: context *transport* (filesystem/proof reads are
  behind `boot/`'s `ProofFsRequest` IoClient, §1.3).
- Neighbors: feeds worker execution in §1.30; tests in §1.25
  (`tests/context_proofs_offline.rs` via `#[path]`, `:9-11`, plus
  `candidate_source` / `model_route_proofs` test files).

### 1.25 `src/manager/strategies/context/tests/` (test-files only)

- Responsibility: `#[path]`-wired offline proof/context tests for §1.24.
- Belongs: test files only; no `mod.rs`, no production code.

### 1.26 `src/manager/strategies/context/context_providers/`

- Responsibility: "Peer, review, and workspace provider strategies"
  (`context_providers/mod.rs:1`).
- Belongs: `build`, `lease`, `peer`, `review`, `workspace`
  (`:3-10`); providers re-exported at `:15-18`
  (`BuildContextProvider`, `PeerContextProvider`,
  `ReviewContextProvider`, `CandidateSources`). Factory functions
  are re-exported from `boot::worker_contexts` (`:12-14`) — an
  upward dependency worth noting (see D6 in §4).
- Does not belong: proof verification policy (§1.24) or SQL.
- Neighbors: child of §1.24; validation tests in §1.27
  (`tests/validation.rs` via `#[path]`, `:7-9`).

### 1.27 `src/manager/strategies/context/context_providers/tests/` (test-files only)

- Responsibility: provider validation tests for §1.26.
- Belongs: test files only; no `mod.rs`, no production code.

### 1.28 `src/manager/strategies/delivery/`

- Responsibility: "Store strategies for publication, merge, and
  release" (`src/manager/strategies/delivery/mod.rs:1`).
- Belongs: four public adapters (`:3-6`): `delivery_repair_adapter`,
  `delivery_workers_adapter`, `external_delivery_adapter`,
  `publication_store_adapter`. Root-re-exported at `src/lib.rs:27-30`.
- Does not belong: publication policy (owned by
  `forge-work-publication`; composed in
  `boot/publication_composition`), or merge execution.
- Neighbors: sibling of §1.21/§1.24; tests in §1.29
  (`external_delivery_offline`, `publication_store_offline`,
  `delivery_workers_offline`, `repair_generation`).

### 1.29 `src/manager/strategies/delivery/tests/` (test-files only)

- Responsibility: offline delivery-adapter tests for §1.28.
- Belongs: test files only; no `mod.rs`, no production code.

### 1.30 `src/manager/strategies/worker/`

- Responsibility: "Worker, reconciler, review, and usage store
  strategies" (`src/manager/strategies/worker/mod.rs:1`).
- Belongs: four public modules (`:3-6`): `review_store`,
  `usage_store_adapter`, `worker_adapter`,
  `worker_adapter_reconciler`. Root-re-exported at `src/lib.rs:37-39`.
- Does not belong: worker lifecycle policy (owned by
  `forge-work-worker`; state held in §1.18's `PgWorkStore`).
- Neighbors: sibling of §1.21/§1.24/§1.28; tests in §1.31
  (`tests/worker_usage_offline.rs` via `#[path]`, `:8-10`).

### 1.31 `src/manager/strategies/worker/tests/` (test-files only)

- Responsibility: offline worker/usage tests for §1.30.
- Belongs: test files only; no `mod.rs`, no production code.

### 1.32 `src/manager/tests/`

- Responsibility: "Validation tests for reviewed resource metadata"
  (`src/manager/tests/mod.rs:1`): `policy`, `session_lifetimes` (`:3-5`).
- Belongs: `#[cfg(test)]`-only tests (`src/manager/mod.rs:10-11`).
- Does not belong: production code; strategy tests live in §1.20.

### 1.33 `src/task/`

- Responsibility: typed command surface. "Typed PostgreSQL CRUD
  commands and their task entry point" (`src/task/mod.rs:1`).
- Belongs: request/outcome value types and the task runner —
  `command.rs` (`CrudRequest`, `CrudOperation`, `CrudOutcome`, …,
  re-exported `:14-16`), `admin.rs` (`AdminTask`, `AdminRequest`, …,
  `:10-13`), `run.rs` (`CrudTask`, `:17`).
- Does not belong: SQL execution (delegated through `manager/` and
  `io_client/`), or HTTP concerns (only in `proxy/`, §1.34).
- Notable files: `run.rs` (`CrudTask`), `command.rs`, `admin.rs`
  (`admin_identifier`, `:9`).
- Neighbors: public at crate root (`pub mod task`, `src/lib.rs:7`),
  root-re-exported as `forge_postgres::{inference_runs, proxy}`
  (`src/lib.rs:42`). This is the header-routed task entry point
  other services call; tests in §1.36.

### 1.34 `src/task/proxy/`

- Responsibility: "Optional, closed PostgreSQL HTTP proxy. Direct
  adapters remain independent" (`src/task/proxy/mod.rs:1`).
- Belongs: bounded HTTP host in `service.rs` (`ProxyServer`; auth
  precedes body parsing, `src/task/proxy/service.rs:1,15-23`),
  `config.rs` (`ProxyConfig`, `Caller`, `:9`), `plan.rs`
  (`OperationPlan`, `catalog`, `ProxyError`, `:10`),
  `notifications.rs` (`Notifications`, `:15`), and `store.rs`
  (`register_proxy`, `ProxyFactory`, `:13`).
- Does not belong: direct-adapter logic — the doc comment's
  independence clause is the boundary; the native path (§1.15)
  must never route through here (`Cargo.toml:7` says the same).
- Neighbors: child of §1.33; served by `src/bin/forge-pg-proxy.rs`
  (§1.2). Store registration mirrors `boot/`'s registrar pattern
  (`register_proxy` / `register_proxy_with`, `:12-13`). Tests §1.35.

### 1.35 `src/task/proxy/tests/` (test-files only)

- Responsibility: proxy integration/service tests wired by
  `#[path]` from the parent (`task/proxy/mod.rs:17-19`):
  `integration.rs`, plus `service.rs`, `notifications.rs`,
  `query.rs` scenario files.
- Belongs: test files only; no `mod.rs`, no production code.

### 1.36 `src/task/tests/`

- Responsibility: "Public task behavior over the scripted client"
  (`src/task/tests/mod.rs:1`); single child `crud` (`:3`).
- Belongs: `#[cfg(test)]`-only tests (`src/task/mod.rs:6-7`) run
  against §1.17's scripted fixtures — public behavior is verified
  without a database.
- Does not belong: production code.

### 1.37 `src/util/`

- Responsibility: shared, dependency-light validation. "Shared
  validation for declared CRUD identifiers and request values"
  (`src/util/mod.rs:1`).
- Belongs: `fields.rs` (`valid_fields`, `FIELD_BYTES`, `:9`),
  `identifier.rs` (`quote_identifier`, `:10`), `service_dns.rs`
  (`is_service_dns`, `:11`) — all crate-private — plus the two
  shared work helpers: public `work_common.rs` (`:13`,
  root-re-exported `src/lib.rs:43`) and crate-private
  `workspace_snapshot.rs` (`:14`, `src/lib.rs:44`).
- Does not belong: anything needing a database handle, a trait
  object, or Forge-domain policy. If a helper needs `Tx`, it
  belongs in `dao/`; if it needs a grant, in `manager/`.
- Notable files: `work_common.rs` — canonical serialization,
  advisory-lock constants, error mapping (`ADVISORY_LOCK_SALT`,
  `NOTIFY_CHANNEL`, `MAX_REVISION` at
  `src/util/work_common.rs:9-16`; `col`/`work_err` helpers `:21-35`).
- Neighbors: private at crate root (`mod util`, `src/lib.rs:8`);
  the crate's lowest layer — everything may use it, it uses
  nothing above it. Tests in §1.38.

### 1.38 `src/util/tests/`

- Responsibility: "Shared identifier, field, and connection address
  validation" (`src/util/tests/mod.rs:1`); single child
  `validation` (`:3`).
- Belongs: `#[cfg(test)]`-only tests (`src/util/mod.rs:6-7`).
- Does not belong: production code.

### Directory index (41 directories)

`src/` (§1.1), `src/bin/` (§1.2), `src/boot/` (§1.3),
`src/boot/compatibility/` (§1.4), `src/boot/runner_composition/`
(§1.5), `src/boot/runner_composition/tests/` (§1.6),
`src/boot/tests/` (§1.7), `src/dao/` (§1.8), `src/dao/strategies/`
(§1.9), `src/dao/strategies/workflow_adapter/` (§1.10),
`src/dao/strategies/workflow_adapter/tests/` (§1.10a),
`src/dao/strategies/external_adapter/` (§1.11),
`src/dao/strategies/external_adapter/tests/` (§1.11a),
`src/dao/projection/` (§1.12), `src/dao/projection/tests/`
(§1.12a), `src/dao/tests/` (§1.13),
`src/io_client/` (§1.14), `src/io_client/strategies/` (§1.15),
`src/io_client/strategies/tests/` (§1.16), `src/io_client/tests/`
(§1.17), `src/manager/` (§1.18), `src/manager/strategies/` (§1.19),
`src/manager/strategies/tests/` (§1.20),
`src/manager/strategies/work/` (§1.21),
`src/manager/strategies/work/tests/` (§1.22),
`src/manager/strategies/work/work_decision_more/` (§1.23),
`src/manager/strategies/context/` (§1.24),
`src/manager/strategies/context/tests/` (§1.25),
`src/manager/strategies/context/context_providers/` (§1.26),
`src/manager/strategies/context/context_providers/tests/` (§1.27),
`src/manager/strategies/delivery/` (§1.28),
`src/manager/strategies/delivery/tests/` (§1.29),
`src/manager/strategies/worker/` (§1.30),
`src/manager/strategies/worker/tests/` (§1.31),
`src/manager/tests/` (§1.32), `src/task/` (§1.33),
`src/task/proxy/` (§1.34), `src/task/proxy/tests/` (§1.35),
`src/task/tests/` (§1.36), `src/util/` (§1.37),
`src/util/tests/` (§1.38).
Adjacent but out of scope: crate-root `tests/` (integration tests
such as `tests/main_merge_admission.rs`) and `src/bin/`'s binaries'
`Cargo.toml` declarations — noted in §3, not counted above.

## 2. Audit: every `lib.rs` / `mod.rs` against the reference-only rule

Leonardo's rule: a `lib.rs` or `mod.rs` may ONLY declare modules
(`mod` / `pub mod`, including `#[cfg]`- and `#[path]`-gated
declarations) and re-export (`pub use` / `pub(crate) use` /
`pub(super) use`). It must contain no struct, enum, trait, impl,
function, or constant of its own.

Method: every file below was read in full at the reviewed HEAD,
and a crate-wide search over `src/**/mod.rs` and `src/**/lib.rs`
for definition keywords (`fn`, `struct`, `enum`, `trait`, `impl`,
`const`, `static`, `type`) returned zero matches. Result:
**30 files audited, 0 violations.** Each file is explicitly
cleared below; "clean" means its only items are the `//!` doc
comment, module declarations, and `use` re-exports.

- `src/lib.rs` — CLEAN. Modules `:3-8`, re-exports `:10-59` only.
- `src/boot/mod.rs` — CLEAN. Modules `:9-95`, re-exports throughout;
  no definitions.
- `src/boot/compatibility/mod.rs` — CLEAN. Three `pub mod` lines
  (`:3-5`) and a doc comment; the exemplar shim file.
- `src/boot/runner_composition/mod.rs` — CLEAN (see observation O1).
  Modules `:18-110`, re-exports `:19-22,48,60-61` only.
- `src/boot/tests/mod.rs` — CLEAN. Three `mod` lines (`:3-5`).
- `src/dao/mod.rs` — CLEAN. Modules `:3-55`, re-exports `:22-52`.
- `src/dao/strategies/mod.rs` — CLEAN. Five `mod` lines (`:3-7`).
- `src/dao/strategies/workflow_adapter/mod.rs` — CLEAN (see O2).
  Modules `:7-48`, re-exports `:20`.
- `src/dao/strategies/external_adapter/mod.rs` — CLEAN (see O2).
  Modules `:3-23`, re-exports `:4-5`.
- `src/dao/projection/mod.rs` — CLEAN. Four `pub(crate) mod` lines
  (`:3-6`); no re-exports needed.
- `src/dao/tests/mod.rs` — CLEAN. Five `mod` lines (`:3-8`).
- `src/io_client/mod.rs` — CLEAN (see O3). Modules `:3-70`,
  re-exports `:18-57`.
- `src/io_client/strategies/mod.rs` — CLEAN. Modules `:3-17`,
  re-exports `:19-31`.
- `src/io_client/strategies/tests/mod.rs` — CLEAN. One `mod` (`:3`).
- `src/io_client/tests/mod.rs` — CLEAN. Two `mod` lines (`:3-5`).
- `src/manager/mod.rs` — CLEAN. Modules `:3-33`, re-exports `:13-31`.
- `src/manager/strategies/mod.rs` — CLEAN. Modules `:3-33`,
  re-exports `:16-28`.
- `src/manager/strategies/tests/mod.rs` — CLEAN. Six `mod` lines
  (`:3-10`).
- `src/manager/strategies/work/mod.rs` — CLEAN. Modules `:3-32`,
  all declarations; no re-exports needed.
- `src/manager/strategies/work/work_decision_more/mod.rs` — CLEAN.
  Modules `:3-5`, `pub(crate) use` `:7-9`.
- `src/manager/strategies/context/mod.rs` — CLEAN. Modules `:3-11`.
- `src/manager/strategies/context/context_providers/mod.rs` —
  CLEAN. Modules `:3-10`, re-exports `:12-18` (see D6, §4).
- `src/manager/strategies/delivery/mod.rs` — CLEAN. Four `pub mod`
  lines (`:3-6`); the minimal-form exemplar.
- `src/manager/strategies/worker/mod.rs` — CLEAN. Modules `:3-10`.
- `src/manager/tests/mod.rs` — CLEAN. Two `mod` lines (`:3-5`).
- `src/task/mod.rs` — CLEAN. Modules `:3-20`, re-exports `:9-17`.
- `src/task/proxy/mod.rs` — CLEAN. Modules `:2-19`, re-exports
  `:8-21`.
- `src/task/tests/mod.rs` — CLEAN. One `mod` line (`:3`).
- `src/util/mod.rs` — CLEAN. Modules `:3-14`, re-exports `:9-11`.
- `src/util/tests/mod.rs` — CLEAN. One `mod` line (`:3`).

Observations (not violations — none of these is a struct, enum,
trait, impl, function, or constant, so the rule as stated passes;
a stricter future skill may still want to govern them):

- O1 — `src/boot/runner_composition/mod.rs:25-82`: ~55 lines of
  `#[cfg(all(test, feature = "test-support"))]` plain `use`
  imports (not re-exports), several `#[allow(unused_imports)]`.
  Legal under the rule, but it is the only `mod.rs` whose
  declarations serve test compilation rather than the module tree.
- O2 — `src/dao/strategies/workflow_adapter/mod.rs:22-30` and
  `external_adapter/mod.rs:11-13`: `#[cfg(test)] use` imports that
  pull sibling internals (`sql_binding::{bind, col_type, …}`) into
  the `mod.rs` namespace for test files. Same class as O1.
- O3 — `src/io_client/mod.rs:60-70`: three `#[path = "tests/…"]`
  fixture modules. Still pure declarations, but the file system
  layout (fixtures under `tests/`) and the module layout
  (`io_client::pg_fixture`) disagree; see D4 in §4.
- O4 — `src/lib.rs:46-59`: root re-exports reach *through*
  intermediate re-export chains (e.g. `pub use branch::…` at `:46`
  resolves via `dao`'s re-export at `src/dao/mod.rs:38` and
  `boot::compatibility` at `:10`). Clean, but the facade's depth
  means renaming a leaf breaks the root; see D1 in §4.

## 3. Blueprint: the canonical boot-managed crate template

Generalized from what `forge-postgres` actually does. A new
boot-managed crate should be laid out as:

```text
src/
  lib.rs            # facade only: mod decls + pub use flattening (§1.1)
  bin/              # thin binaries: argv + exit codes only (§1.2)
  boot/             # composition root (§1.3)
    mod.rs          #   registrar + factories + binding constants
    config.rs       #   typed config (cf. PgConfig, boot/config.rs:6)
    registration.rs #   register / register_with / *_with doubles seam
    memory.rs       #   in-memory doubles, test-gated re-export
    compatibility/  #   legacy public-path shims, shims only (§1.4)
    <host>_composition/  # one dir per host process (§1.5)
    tests/          #   offline registrar/factory tests (§1.7)
  io_client/        # native client contracts (§1.14)
    mod.rs          #   traits: Statement/Session/Transaction clients
    error.rs        #   the crate's one adapter error type
    strategies/     #   native impl + #[cfg(test)] scripted impl (§1.15)
    tests/          #   contract tests + gated fixtures (§1.17)
  dao/              # SQL binding (§1.8)
    mod.rs          #   session handle, Tx, flat DAOs
    tx.rs           #   Tx over injected StatementClient (dao/tx.rs:12)
    strategies/     #   per-port SQL adapters (§1.9-§1.11)
    projection/     #   pub(crate) read-only SELECT shaping (§1.12)
    tests/          #   prepared-SQL / parameter tests (§1.13)
  manager/          # pure policy + strategy selection (§1.18)
    mod.rs          #   grants, plans, orchestrator, store facade
    strategies/     #   concrete strategies (§1.19)
      <domain>/     #   one pub mod per operation family (§1.21)
      tests/        #   direct strategy tests (§1.20)
    tests/          #   policy/metadata validation (§1.32)
  task/             # typed commands, header-routed entry (§1.33)
    mod.rs          #   request/outcome types + task runner
    proxy/          #   optional closed HTTP proxy, if needed (§1.34)
    tests/          #   public behavior over scripted client (§1.36)
  util/             # dependency-light shared validation (§1.37)
    tests/          #   validator tests (§1.38)
tests/              # crate-root integration tests (outside src/)
Cargo.toml          # features: pg-fixture / test-support / test-doubles
```

Invariants of the template, each visible in `forge-postgres`:

1. Boot selects, layers execute. `boot/` is the only module that
   knows every layer; `lib.rs:3-8` keeps `dao`, `manager`, `util`
   private and publishes a curated facade instead.
2. Injection at the I/O boundary. DAOs never open connections:
   `Tx` wraps `&mut dyn StatementClient` (`src/dao/tx.rs:12-15`);
   strategies execute, `dao/` authors SQL (§1.15 vs §1.8).
3. Native/scripted strategy pair. Every `io_client` contract has a
   native strategy and a `#[cfg(test)]` scripted double
   (`src/io_client/strategies/mod.rs:11-12,21-23`), so `manager/`
   and `task/` tests need no database (§1.36).
4. Mirror trees for binding vs policy. `dao/strategies/` (SQL) and
   `manager/strategies/` (decisions) split the same domains two
   ways (§1.9, §1.19); neither reaches into the other's job.
5. Tests live beside the layer they prove, in a `tests/`
   subdirectory gated by `#[cfg(test)]`, with `*_offline` naming
   for no-database tests (§1.13, §1.22) and live tests beside
   their composition (§1.6). Shared fixtures exist in exactly one
   place (`io_client/tests/`, §1.17) behind Cargo features
   (`Cargo.toml:13-15`).
6. One error type, defined beside the client contracts
   (`io_client/error.rs:7`), root-re-exported once
   (`src/lib.rs:50`), categorized from SQLSTATE in one function
   (`error.rs:58`).
7. Compatibility is a directory, not a habit: legacy paths are
   preserved in `boot/compatibility/` (§1.4), never by keeping old
   names scattered through owning modules.

## 4. Skill-foundation rules and named deviations

Mechanically checkable rules for a future "forge managed crate"
skill. Each rule states its check and the `forge-postgres` evidence
it generalizes. Deviations (D1-D8) are where this crate departs
from its own pattern; a skill should flag them in new crates and
grandfather them here only explicitly.

- R1 Reference-only roots. Check: parse every `lib.rs`/`mod.rs`;
  fail on any `fn`/`struct`/`enum`/`trait`/`impl`/`const`/
  `static`/`type` item. Evidence: 30/30 files clean (§2).
- R2 Six-module skeleton. Check: `lib.rs` declares `boot`,
  `io_client`, `task` public and `dao`, `manager`, `util`
  private (or the crate's documented equivalent). Evidence:
  `src/lib.rs:3-8`.
- R3 Boot is the only composition root. Check: only `boot/**`
  (and `lib.rs`) may import from all of `dao`, `manager`,
  `io_client` at once; `dao` must not import `manager`, `manager`
  must not open connections. Evidence: §1.3, §1.8, §1.18.
- R4 Injected I/O. Check: no `tokio_postgres` connection
  construction outside `io_client/strategies/` and `boot/`;
  DAOs take `Tx`/client traits. Evidence: `src/dao/tx.rs:12-29`.
- R5 Native/scripted pair. Check: every `io_client` trait has a
  native strategy file and a `#[cfg(test)]` scripted counterpart.
  Evidence: `src/io_client/strategies/mod.rs:11-23`.
- R6 Tests beside the layer. Check: each top-level module has a
  `tests/` child declared `#[cfg(test)]`; no test code in
  production files; offline tests named `*_offline`. Evidence:
  §1.7, §1.13, §1.20, §1.32, §1.36, §1.38.
- R7 One fixture home. Check: shared fixtures only under
  `io_client/tests/`, gated by `pg-fixture`/`test-doubles`
  features. Evidence: `src/io_client/mod.rs:60-70`,
  `Cargo.toml:13-15`. (But see D4.)
- R8 One error type. Check: a single adapter error enum beside
  the client contracts, re-exported once at the root. Evidence:
  `src/io_client/error.rs:7`, `src/lib.rs:50`.
- R9 Compatibility shims only in `compatibility/`. Check: no
  deprecated re-export outside `boot/compatibility/`. Evidence:
  `src/boot/compatibility/mod.rs:1-5`, `src/lib.rs:10`.
- R10 One public module per operation family in strategy trees.
  Check: `manager/strategies/<domain>/mod.rs` declares only
  `pub mod <family>` entries plus `#[path]` test wiring.
  Evidence: `src/manager/strategies/work/mod.rs:4-22`.

Named deviations of `forge-postgres` from its own pattern:

- D1 Facade depth and aliasing. `src/lib.rs:46-59` re-exports
  through private modules and alias chains (`DatabaseSession` as
  both `DatabaseSession` and `PgSession`, `:48-49`; `gpu_store`
  as `gpu_adapter`, `:40`). New crates should re-export from the
  owning module once, without dual names.
- D2 Test-only `use` bulk in a root `mod.rs`.
  `src/boot/runner_composition/mod.rs:25-82` (observation O1):
  legal, but a skill should require such imports to live in the
  test files themselves.
- D3 Dual naming for one strategy. The GPU store appears as
  `gpu_store` (module), `DirectGpuStore` (type), and `gpu_adapter`
  (root alias) (`src/lib.rs:40`, `src/manager/mod.rs:31`). One
  concept should carry one name per layer.
- D4 Fixtures compiled from the test tree. `pg_fixture`,
  `workspace_fixture`, `control_fixture` live under
  `io_client/tests/` but are attached as `io_client::*` modules
  via `#[path]` (`src/io_client/mod.rs:60-70`), so the module tree
  and file tree disagree. Prefer fixtures as real siblings.
- D5 Overflow naming. `work_decision_more/` (§1.23) is a second
  decision module created when `work_decision` grew; the `*_more`
  suffix encodes history, not a domain. Split by operation family
  (R10) instead.
- D6 Upward re-export. `manager/strategies/context/
  context_providers/mod.rs:12-14` re-exports factory functions
  from `boot::worker_contexts`, i.e. `manager/` (lower layer)
  surfaces `boot/` (composition root) items. Composition should
  flow downward only (R3); factories belong in `boot/` alone.
- D7 Two test-wiring styles. Some `tests/` directories have their
  own `mod.rs` (§1.7, §1.13, §1.32), others exist only as
  `#[path]` targets with no `mod.rs` (§1.6, §1.10a, §1.22). A
  skill should pick one style — the `mod.rs` form — and require
  it uniformly.
- D8 Scripted-double name collision. `ScriptedSessionProvider`
  (`src/boot/memory_session.rs:396`, §1.3) and `ScriptedCrudClient`
  (`src/io_client/strategies/scripted.rs:12`, §1.15) share the
  `Scripted*` name shape but are different doubles at different
  layers: the former scripts sessions/statements/transactions
  (`SessionProvider` / `StatementProvider` / `TransactionClient`),
  the latter scripts CRUD queries (`IoClient`, `CrudQuery` →
  `Vec<CrudRow>`). Readers must qualify by layer; new crates
  should name doubles for the contract they fake.

End of notes. Reviewed HEAD:
`8c0051303ee4e6332c1f3be9c781652d894f560d`; directories covered:
41; `lib.rs`/`mod.rs` files audited: 30; violations found: 0.





