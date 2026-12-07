# `forge-mcp` Restructuring Complete

Branch: `feature/agy`
Final code restructuring SHA: `fb7a2ac017be04588e8fdf73ca93ad9826087401`
Blueprint: `docs/architecture/forge-postgres-module-blueprint.md`

Note: Build and test verification (`cargo check` / `cargo test`) was intentionally omitted during this restructuring-only round per instructions.

## Final Module Layout (`src/rust/forge-mcp/src/`)

```text
src/
  lib.rs                   # reference-only facade (pub mod boot, pub mod contract + explicit flat re-exports)
  boot/                    # composition root contract & in-memory doubles
    mod.rs                 # reference-only
    config.rs              # Config & validation
    error.rs               # BootError
    factory.rs             # ClientFactory, Factories
    registration.rs        # register_with, GROUP_ID, MISSION_CONTROL_BINDING, IoClient type aliases
    memory.rs              # #[cfg(any(test, feature = "test-doubles"))] FakePort, MemorySeed, register
    tests/                 # offline boot registry & factory conformance tests
      mod.rs               # reference-only
      conformance.rs       # 4 conformance tests
  contract/                # MCP protocol & consumer-owned port contract layer
    mod.rs                 # reference-only
    codec.rs               # parse_tool_call, response_to_json (+ private req_str, req_u64)
    error.rs               # McError (single domain/port error type)
    port.rs                # MissionControlPort trait
    prompt.rs              # TASK_AUTHORING_PROMPT template
    registry.rs            # ToolDescriptor, TOOLS, tool_descriptor
    request.rs             # McRequest, WorkSubmit, Decide, WORK_SUBMIT_TOOL, WORK_SUBMIT_DESTINATION
    response.rs            # McResponse, WorkView, WorkflowView, EventView
    tests/                 # contract, registry, error taxonomy, and JSON codec unit tests
      mod.rs               # reference-only
      contract.rs          # 7 unit tests (moved from src/contract_test.rs)
```

## What Moved Where

1. `1c0b8607a424718774311c5c347c1d5ff7cfc55f` — **Boot layer (`boot/`)**: split `src/boot/registration.rs` into `src/boot/{config,error,factory,registration}.rs`, updated `src/boot/memory.rs` and reference-only `src/boot/mod.rs`, and moved `src/boot/tests.rs` into `src/boot/tests/conformance.rs` behind a reference-only `src/boot/tests/mod.rs`.
2. `fb7a2ac017be04588e8fdf73ca93ad9826087401` — **Contract layer (`contract/`)**: split monolithic `src/contract.rs` into `src/contract/{codec,error,port,prompt,registry,request,response}.rs` with a reference-only `src/contract/mod.rs`, moved `src/contract_test.rs` into `src/contract/tests/contract.rs` behind a reference-only `src/contract/tests/mod.rs` (removing the `#[path = "contract_test.rs"]` attribute and replacing `use super::*` with explicit imports), and replaced the glob `pub use contract::*;` in `src/lib.rs` with explicit flat root re-exports.

## Adaptations from the `forge-postgres` Blueprint

- **No `dao/`, `manager/`, `task/`, `util/`, or `io_client/strategies/` directories**: `forge-mcp` is a pure, zero-I/O MCP protocol and port-contract crate. Concrete transports (dispatch HTTP writes, read-only PostgreSQL reads, MCP server host) live in separate crates (`forge-mcp-host`, `forge-mcp-db`). Instead of introducing empty or artificial PostgreSQL layers, the crate preserves its two real top-level modules:
  - `boot/` mirrors the blueprint's composition-root contract (`config`, `error`, `factory`, `registration`, feature-gated `memory` doubles, and `tests/`).
  - `contract/` owns the consumer-owned port (`port.rs`), single domain error taxonomy (`error.rs`, following blueprint rule R8), typed request/response DTOs (`request.rs`, `response.rs`), static tool/prompt metadata (`registry.rs`, `prompt.rs`), and pure JSON argument/response codec (`codec.rs`), with unit tests beside it in `contract/tests/`.
- **Uniform `tests/mod.rs` wiring**: both test suites (`src/boot/tests/` and `src/contract/tests/`) use `mod.rs` rather than `#[path]` attributes (avoiding blueprint deviation D7).
- **No `compatibility/` shim needed**: existing public paths (`forge_mcp::*`, `forge_mcp::contract::*`, `forge_mcp::boot::*`, and `forge_mcp::boot::memory::*`) are preserved directly by `src/lib.rs`, `src/contract/mod.rs`, and `src/boot/mod.rs`.

## Verification Summary

- **Reference-only roots (R1)**: audited all 5 `lib.rs` / `mod.rs` files (`src/lib.rs`, `src/boot/mod.rs`, `src/boot/tests/mod.rs`, `src/contract/mod.rs`, `src/contract/tests/mod.rs`). Zero `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, or `type` definitions found.
- **Tests beside their layer (R6 / D7)**: all 11 `#[test]` functions live under `src/boot/tests/conformance.rs` (4) and `src/contract/tests/contract.rs` (7). Zero inline tests in production files and zero `#[path]` attributes remain.
- **Public API stability**: all 17 contract items remain exported at both `forge_mcp::*` and `forge_mcp::contract::*`, and all boot/memory items remain exported at `forge_mcp::boot::*` and `forge_mcp::boot::memory::*`. No dependent crates required edits.
