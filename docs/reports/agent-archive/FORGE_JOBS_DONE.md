# forge-jobs reorganization — done

Pure reorganization of `src/rust/forge-jobs` following
`docs/architecture/forge-postgres-module-blueprint.md`: `lib.rs`/`mod.rs`
files are reference-only (module declarations + `pub use` re-exports),
files are grouped by layer/responsibility, and tests sit beside the layer
they prove. No behavior changes, no logic edits, no new dependencies.

## Steps completed

1. `src/store.rs` split into the `src/store/` module directory (below).
2. `src/worker.rs` split into the `src/worker/` module directory (below).
3. `src/boot/tests.rs` (several conformance groups) split into
   `src/boot/tests/` files by group (below).
4. This file records the final layout.

## Final layout

```text
src/rust/forge-jobs/
  Cargo.toml                  # forge-jobs; feature: test-doubles
  README.md
  examples/sum.rs             # host example (register_store/register_worker)
  tests/durable.rs            # crate-root integration tests (public facade)
  src/
    lib.rs                    # facade only: pub mod boot; mod jobs/store/worker;
                              #   pub use re-exports (see "Public paths")
    jobs.rs                   # reference-only: mod bridge/types + re-exports
    jobs/types.rs             # domain types, validation, JobStore port
    jobs/bridge.rs            # typed-command bridge (bridge/authenticated_bridge)
    store.rs                  # emptied by the move (0 bytes, unwired remnant)
    store/mod.rs              # reference-only: mod config/file_store/job_store/records
    store/records.rs          # on-disk record types + store constants (pub(super))
    store/config.rs           # StoreConfig, StoreFactory, register_store,
                              #   register_private_store (unix)
    store/file_store.rs       # FileStore: open/access/publish + snapshot load
    store/job_store.rs        # JobStore impl for FileStore (submit/status/
                              #   cancel/claim/renew/finish)
    worker.rs                 # emptied by the move (0 bytes, unwired remnant)
    worker/mod.rs             # reference-only: mod config/factory/runtime
    worker/config.rs          # WorkerConfig + validation
    worker/factory.rs         # WorkerRecipe, WorkerFactory, register_worker
    worker/runtime.rs         # Worker thread: claim -> execute -> finish loop
    boot/mod.rs               # reference-only: mod config/registration + re-exports
    boot/config.rs            # boot Config, BootError
    boot/registration.rs      # register/register_with/factories/bindings;
                              #   wires tests via #[cfg(test)] #[path = "tests/mod.rs"]
    boot/memory.rs            # boot::memory in-memory doubles (test-doubles)
    boot/tests.rs             # split marker only (doc comment; unwired)
    boot/tests/mod.rs         # reference-only: mod registration/registry/execution
    boot/tests/registration.rs  # register() zero-I/O conformance
    boot/tests/registry.rs      # duplicate/freeze registry conformance
    boot/tests/execution.rs     # freeze-create-execute over memory doubles
```

## Public paths (preserved)

- Crate root (`src/lib.rs`): `boot` (public module); `jobs::{authenticated_bridge,
  bridge, Claim, Command, JobError, JobId, JobStore, Kind, Owner, Receipt, Reply,
  State, Status, Work}`; `store::{register_store, FileStore, StoreConfig,
  StoreFactory}` and `store::register_private_store` (`#[cfg(unix)]`);
  `worker::{register_worker, Worker, WorkerConfig, WorkerFactory, WorkerRecipe}`.
- `forge_jobs::store::{register_store, register_private_store (unix), FileStore}`
  via `store/mod.rs` re-exports; `StoreConfig`/`StoreFactory` via `store::config`.
- `forge_jobs::worker::{WorkerConfig, register_worker, WorkerFactory,
  WorkerRecipe, Worker}` via `worker/mod.rs` re-exports.
- `forge_jobs::boot::{Config, BootError, register, register_with,
  register_worker_group, register_legacy_store, register_legacy_worker,
  Factories, …}` via `boot/mod.rs` re-exports; `boot::memory` under
  `#[cfg(any(test, feature = "test-doubles"))]`.

## Test placement

- Boot conformance tests live in `src/boot/tests/` beside `boot/`, wired from
  `src/boot/registration.rs:266-268` (`#[cfg(test)] #[path = "tests/mod.rs"]`),
  so they run as `boot::registration::tests::{registration, registry, execution}`.
- Crate-root integration tests remain in `tests/durable.rs`; the runnable
  example remains in `examples/sum.rs`.

## Notes

- No `cargo` build/test was run for this reorganization round (per task
  instructions); verification was by file inspection only.
- `src/store.rs`, `src/worker.rs` (0 bytes) and `src/boot/tests.rs`
  (doc-comment marker) remain on disk as emptied/split remnants of the
  moves; the live modules are the `store/`, `worker/` and `boot/tests/`
  directories above.
