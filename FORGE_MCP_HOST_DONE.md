# `forge-mcp-host` Restructuring Complete

Branch: `feature/agy`
Final code restructuring SHA: `a50b5d7ee45f909a28f2581a76107289753e6abc`
Blueprint: `docs/architecture/forge-postgres-module-blueprint.md`

Note: Build and test verification (`cargo check` / `cargo test`) was intentionally omitted during this restructuring-only round per instructions.

## Final Module Layout (`src/rust/forge-mcp-host/src/`)

```text
src/
  lib.rs                   # reference-only facade (boot, server public; backend, read_client private + flat re-exports)
  main.rs                  # thin single-binary CLI entry point (argv/env selection -> boot::assemble -> stdio/HTTP)
  boot/                    # composition root
    mod.rs                 # reference-only
    config.rs              # Config & BootError
    memory.rs              # #[cfg(any(test, feature = "test-doubles"))] AsyncFakePort & forge_mcp memory re-exports
    registration.rs        # LiveIoClient, factories, ServerRecipe, register / register_with / assemble / assemble_with_reads
    tests/                 # offline boot registration and injected live-read tests
      mod.rs               # reference-only
      live_reads.rs        # live server boot path with substituted ReadClient double
      registration.rs      # 4 boot registry & factory conformance tests
  read_client/             # read-only PostgreSQL I/O client contract and strategy (io_client equivalent)
    mod.rs                 # reference-only
    port.rs                # ReadClient trait, ReadRequest, ReadFuture
    strategies/            # concrete read client implementations
      mod.rs               # reference-only
      postgres.rs          # PostgresReader over forge_postgres::open_native_session
  backend/                 # Mission Control backend selector and concrete port implementations
    mod.rs                 # reference-only
    selector.rs            # Backend enum (Fake / Live) implementing MissionControlPort
    fake.rs                # FakePort canned in-memory implementation
    live.rs                # LivePort (ReadClient reads + runner dispatch HTTP writes)
  server/                  # transport-neutral MCP protocol surface
    mod.rs                 # reference-only
    handler.rs             # McpServer & rmcp::ServerHandler implementation
    schema.rs              # JSON input schemas for exposed Mission Control tools
    tests/                 # handler unit tests and duplex-stream wire protocol tests
      mod.rs               # reference-only
      handler.rs           # handler dispatch & input_schema unit tests
      protocol.rs          # JSON-RPC wire protocol tests over tokio::io::duplex
```

Crate-root integration test `src/rust/forge-mcp-host/tests/offline_cli_and_boot.rs` remains unchanged.

## What Moved Where

1. `41ac0f047f7c427ff24f2f1efcbd621c86356ec2` — **Boot layer (`boot/`)**: extracted `Config` and `BootError` from `src/boot/registration.rs` into `src/boot/config.rs`, declared `pub mod memory;` directly in `src/boot/mod.rs` instead of via `#[path]`, and unified `src/boot/tests.rs` into `src/boot/tests/registration.rs` alongside `src/boot/tests/live_reads.rs` behind a reference-only `src/boot/tests/mod.rs`.
2. `d3cf9113d35f225f66deeafc8e74374b1f27f02a` — **Server layer (`server/`)**: split `src/server.rs` and `src/schema.rs` into `src/server/{handler,schema}.rs` with a reference-only `src/server/mod.rs`, and moved `src/server_test.rs` and `src/protocol_test.rs` into `src/server/tests/{handler,protocol}.rs` behind a reference-only `src/server/tests/mod.rs`.
3. `a50b5d7ee45f909a28f2581a76107289753e6abc` — **Backend layer (`backend/`)**: grouped flat root modules `src/backend.rs`, `src/fake.rs`, and `src/live.rs` into `src/backend/{selector,fake,live}.rs` behind a reference-only `src/backend/mod.rs`, while preserving `crate::fake`, `crate::live`, `Backend`, `FakePort`, and `LivePort` via `pub use backend::{fake, live, Backend, FakePort, LivePort};` in `src/lib.rs`.

## Adaptations from the `forge-postgres` Blueprint

- **Host-responsibility layers instead of `dao/`, `manager/`, `task/`, `util/`**: `forge-mcp-host` is the MCP host process that composes a `MissionControlPort` backend and serves it over MCP stdio/Streamable HTTP; it does not own Forge SQL DAOs, CRUD policy managers, or header-routed task runners. Its four top-level layers reflect its actual hosting responsibilities in the blueprint's spirit:
  - `boot/` is the composition root (`config`, `memory`, `registration`, `tests/`).
  - `read_client/` is the crate's `io_client/` equivalent: read contract (`port.rs`) separated from the native PostgreSQL implementation (`strategies/postgres.rs`).
  - `backend/` groups the `Backend` selector (`selector.rs`) with its concrete `MissionControlPort` implementations (`fake.rs` and `live.rs`).
  - `server/` owns the transport-neutral `McpServer` handler (`handler.rs`), JSON tool argument schemas (`schema.rs`), and protocol/handler test suites (`tests/`).
- **Single binary kept at `src/main.rs`**: because the crate exposes one default binary (`forge-mcp-host`, referenced via `CARGO_BIN_EXE_forge-mcp-host` in `tests/offline_cli_and_boot.rs`), `src/main.rs` remains in place as a thin argv/env/transport wrapper rather than introducing a `src/bin/` directory or editing `Cargo.toml`.
- **Uniform `tests/mod.rs` wiring**: both unit-test suites (`src/boot/tests/` and `src/server/tests/`) use reference-only `mod.rs` files rather than `#[path]` attributes (avoiding blueprint deviation D7).
- **No `boot/compatibility/` shim tree**: existing public module paths (`forge_mcp_host::fake`, `forge_mcp_host::live`) and root re-exports are preserved directly through `src/lib.rs` and `src/backend/mod.rs`.

## Verification Summary

- **Reference-only roots (R1)**: audited all 8 `lib.rs` / `mod.rs` files (`src/lib.rs`, `src/backend/mod.rs`, `src/boot/mod.rs`, `src/boot/tests/mod.rs`, `src/read_client/mod.rs`, `src/read_client/strategies/mod.rs`, `src/server/mod.rs`, `src/server/tests/mod.rs`). Zero `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, or `type` definitions found.
- **Tests beside their layer (R6 / D7)**: all unit and wire tests live under `src/boot/tests/` and `src/server/tests/` behind `tests/mod.rs`; zero inline tests in production files and zero `#[path]` directives remain.
- **Public API stability**: all public root re-exports (`Backend`, `FakePort`, `LivePort`, `McpServer`, `ServerHandler`, `input_schema`, `ReadClient`, `ReadFuture`, `ReadRequest`), public modules (`boot`, `fake`, `live`, `server`), and `boot::memory` paths remain intact. No dependent crates (`forge-scene`, `forge-mcp-host` integration tests, `src/main.rs`) required edits.
