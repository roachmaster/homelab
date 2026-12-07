# `forge-template` Restructuring Complete

Branch: `feature/agy`
Final code restructuring SHA: `694579019bd2d87476b5f8f8d0e9bb58de0fa0b9`
Blueprint: `docs/architecture/forge-postgres-module-blueprint.md`

Note: Build and test verification (`cargo check` / `cargo test`) was intentionally omitted during this restructuring-only round per instructions.

## Final Module Layout (`src/rust/forge-template/src/`)

```text
src/
  lib.rs                   # reference-only facade (6 top-level modules + flat root re-exports)
  bin/
    forge-template.rs      # thin CLI binary entry point (argv -> cli::run -> ExitCode)
  assembly/                # public startup composition root (typed config, factory, registrar)
    mod.rs                 # reference-only
    config.rs              # RenderConfig, internal Source
    error.rs               # AssemblyError
    factory.rs             # RenderFactory, Renderer
    registration.rs        # register_renderer -> PreparedGroup<RenderFactory>
  cli/                     # public #[cfg(feature = "cli")] single-shot terminal adapter
    mod.rs                 # reference-only
    application.rs         # CLI composition & bridge wiring
    catalog.rs             # command descriptors
    error.rs               # CliError
    input.rs               # CLI argument/input parsing
    io.rs                  # native source/console IoClient + factory/registrar
    runner.rs              # public cli::run entry point
    task.rs                # RenderTask & RendererFactory port
    tests/                 # uniform mod.rs unit test suite beside cli/
      mod.rs               # reference-only
      catalog.rs
      input.rs
      io.rs
      runner.rs
      task.rs
  engine/                  # private template engine (re-exported through lib.rs)
    mod.rs                 # reference-only
    expression.rs          # expression & method-chain parser + tag_end
    parser.rs              # template AST Node & parser
    typing.rs              # conservative static expression typing (Kind, Hint)
    render.rs              # preflight checks & bounded execution
    template.rs            # Template, render, render_with_methods
  methods/                 # private method extension layer (MethodRegistry re-exported at root)
    mod.rs                 # reference-only
    budget.rs              # MethodBudget execution/step/byte accounting
    builtins.rs            # 41 builtin method implementations
    registry.rs            # MethodRegistry & method error helper
  model/                   # private core domain contracts (re-exported at root)
    mod.rs                 # reference-only
    error.rs               # TemplateError (single crate error type)
    limits.rs              # Limits & budget validation
    schema.rs              # Schema, Field
    validation.rs          # validate, validate_schema, validate_value
    value.rs               # Value
  util/                    # private dependency-light shared validation
    mod.rs                 # reference-only
    identifier.rs          # identifier, method_name validators
    tests/                 # unit tests beside util/
      mod.rs               # reference-only
      identifier.rs
```

Crate-root integration tests remain unchanged under `src/rust/forge-template/tests/` (`builtins.rs`, `cli_binary.rs`, `composition.rs`, `consumer_contract.rs`, `methods.rs`, `rendering.rs`, and standalone `tests/consumer/`).

## What Moved Where

1. `53347053c4f40c47bd5c4909d8113f64e7da3e3d` — **CLI root cleanup**: extracted `CliError` into `src/cli/error.rs` and `run` / runner helpers into `src/cli/runner.rs`, making `src/cli/mod.rs` reference-only.
2. `542fa7bfad24a8a8131e9e7fb19d217c2ef9a176` — **CLI unit tests**: moved `src/cli/{catalog_test,input_test,io_test,task_test,tests}.rs` into `src/cli/tests/{catalog,input,io,task,runner}.rs` with a reference-only `src/cli/tests/mod.rs`, removing inline `#[cfg(test)] #[path]` hooks from production leaf files.
3. `e3242cdb549db6031c557bd23e4279a5a196104e` — **Shared validation (`util/`)**: extracted `identifier` and `method_name` from `parser.rs` / `cli/input.rs` into `src/util/identifier.rs` with `src/util/mod.rs` and unit tests in `src/util/tests/identifier.rs`.
4. `bac11bf4c3d26aa5a2bf710d22bb316bb4b62823` — **Core contracts (`model/`)**: split `Value`, `Schema`/`Field`, `Limits`, and `TemplateError` out of `src/template.rs` into `src/model/{value,schema,limits,error}.rs`, moved `src/schema.rs` to `src/model/validation.rs`, and added reference-only `src/model/mod.rs`.
5. `7a46a2c53932bb98fc6a1eb8ec81dad454ddc0b7` — **Method layer (`methods/`)**: split `MethodBudget` out of `src/methods.rs` into `src/methods/budget.rs`, moved `src/methods.rs` to `src/methods/registry.rs` and `src/builtins.rs` to `src/methods/builtins.rs`, and added reference-only `src/methods/mod.rs`.
6. `6dd440147bcedf6b06496eca77f78a8d54bc99c2` — **Startup composition (`assembly/`)**: split `src/assembly.rs` into `src/assembly/{config,error,factory,registration}.rs` with reference-only `src/assembly/mod.rs`.
7. `694579019bd2d87476b5f8f8d0e9bb58de0fa0b9` — **Core engine (`engine/`)**: moved `src/{expression,parser,render,template,typing}.rs` into `src/engine/`, updated intra-engine imports to `super::`, added reference-only `src/engine/mod.rs`, and flattened `Template`, `render`, and `render_with_methods` through `src/lib.rs`.

## Adaptations from the `forge-postgres` Blueprint

- **No `boot/`, `dao/`, or `io_client/` top-level directories**: `forge-template` is a pure in-memory template-engine library crate with no database, SQL binding, or network/socket client contracts. Instead of forcing PostgreSQL-specific names onto it, the blueprint's layered architecture maps onto the crate's real domain boundaries:
  - `assembly/` is the crate's composition root (analog of `boot/`), keeping the existing public `forge_template::assembly` path intact without needing a `compatibility/` shim.
  - `cli/` (gated behind `#[cfg(feature = "cli")]`) is the opt-in terminal/task adapter (analog of `task/`, containing its own narrow `io` `IoClient` boundary).
  - `model/`, `methods/`, and `engine/` separate core value/schema/limit/error contracts, explicit method registry/builtins, and parsing/typing/rendering (analog of `io_client` contracts + `dao` primitives + `manager` orchestration), kept private at `lib.rs` with a curated flat public facade.
  - `util/` directly mirrors the blueprint's lowest dependency-light validation layer.
- **Single error type preserved**: `TemplateError` lives in `src/model/error.rs` and is re-exported once at the crate root (with `AssemblyError` scoped to startup registration in `assembly/error.rs` and `CliError` scoped to the feature-gated CLI adapter).
- **Uniform `tests/mod.rs` wiring**: all unit test suites under `src/` (`src/cli/tests/` and `src/util/tests/`) use `mod.rs` rather than scattered `#[path]` attributes (avoiding blueprint deviation D7). Remaining engine/model/methods/assembly coverage already lives in crate-root integration tests under `tests/`.

## Verification Summary

- **Reference-only roots (R1)**: audited all 9 `lib.rs` / `mod.rs` files (`src/lib.rs`, `src/assembly/mod.rs`, `src/cli/mod.rs`, `src/cli/tests/mod.rs`, `src/engine/mod.rs`, `src/methods/mod.rs`, `src/model/mod.rs`, `src/util/mod.rs`, `src/util/tests/mod.rs`). Zero `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, or `type` definitions found.
- **Public API stability**: `forge_template::{Field, Limits, MethodRegistry, Schema, Template, TemplateError, Value, render, render_with_methods}`, `forge_template::assembly::{AssemblyError, RenderConfig, RenderFactory, Renderer, register_renderer}`, and `forge_template::cli::run` are all preserved at their exact existing paths. No dependent crates required edits.
- **No inline tests in production files**: verified zero `#[test]` attributes outside `tests/` directories.
