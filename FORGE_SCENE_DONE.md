# `forge-scene` Restructuring Complete

Branch: `feature/agy`
Final code restructuring SHA: `f88617b1bdf6f3dbd056d1df58e92c11a53f0e60`
Blueprint: `docs/architecture/forge-postgres-module-blueprint.md`

Note: Build and test verification (`cargo check` / `cargo test`) was intentionally omitted during this restructuring-only round per instructions.

## Final Module Layout (`src/rust/forge-scene/src/`)

```text
src/
  lib.rs                   # reference-only facade (bdd public; codegen, util private + re-exports)
  bin/
    forge-scene.rs         # thin CLI binary (argv parsing -> forge_scene::render::render -> ExitCode)
  bdd/                     # public typed Gherkin BDD parser, voice checker, step registry, and runner
    mod.rs                 # reference-only
    ast.rs                 # Step, Capability, State, Behavior, Scenario, Feature, FEATURE_SCHEMA
    execution.rs           # verify, verify_scenarios entry points
    grammar.rs             # Gherkin parser and ParseError
    steps.rs               # Steps registry, Report, StepError, ensure helper
    voice.rs               # check_voice and VoiceError
    tests/                 # uniform mod.rs unit test suite beside bdd/
      mod.rs               # reference-only
      execution.rs         # scoped scenario execution and unbound-phrase tests
      grammar.rs           # capability/state/behavior parsing and rejection tests
      steps.rs             # placeholder binding, unbound phrase, and failure tests
      voice.rs             # voice-rule enforcement tests
  codegen/                 # build-time scene model, template context flattening, and Rust codegen
    mod.rs                 # reference-only
    scene.rs               # Scene/Port/Verb/Instance/Env model, SceneError, identifier helpers, validator & topological order
    context.rs             # flattens validated Scene into forge_template::Value
    render.rs              # SCENE_TEMPLATE, SCENE_SCHEMA, RenderError, load, render, schema inference
  util/                    # dependency-light shared JSON Schema validation
    mod.rs                 # reference-only
    json_schema.rs         # narrow JSON Schema validator and anchored pattern matcher
    tests/                 # uniform mod.rs unit test suite beside util/
      mod.rs               # reference-only
      json_schema.rs       # identifier pattern and keyword/field validation tests
```

Crate-root assets (`features/*.feature`, `schemas/*.json`, `scenes/*.yaml`, `templates/scene.rs.forge`, `generated/dog.rs`, `examples/dog_client.rs`) and crate-root integration/BDD test binaries and domain-grouped support trees under `src/rust/forge-scene/tests/` remain unchanged.

## What Moved Where

1. `37896c59b8ab14fd2368ccdeb5c4089a219054ab` — **BDD layer (`bdd/`)**: extracted AST types and `FEATURE_SCHEMA` from `src/bdd/mod.rs` into `src/bdd/ast.rs`, extracted inline `execution` unit tests into `src/bdd/tests/execution.rs`, moved `src/bdd/{grammar_test,steps_test,voice_test}.rs` into `src/bdd/tests/{grammar,steps,voice}.rs` behind a reference-only `src/bdd/tests/mod.rs` (removing inline `#[cfg(test)] #[path]` hooks from `grammar.rs`, `steps.rs`, and `voice.rs`), and reduced `src/bdd/mod.rs` to reference-only declarations and re-exports.
2. `8296d40444680a0f9c6bc50dba6af711e7ab9da6` — **Utility layer (`util/`)**: moved `src/json_schema.rs` into `src/util/json_schema.rs` and `src/json_schema_test.rs` into `src/util/tests/json_schema.rs` behind reference-only `src/util/mod.rs` and `src/util/tests/mod.rs` (removing the `#[path]` hook), preserving `forge_scene::json_schema` via `pub use util::json_schema;` in `src/lib.rs`.
3. `f88617b1bdf6f3dbd056d1df58e92c11a53f0e60` — **Scene codegen layer (`codegen/`)**: grouped flat root modules `src/scene.rs`, `src/context.rs`, and `src/render.rs` into `src/codegen/{scene,context,render}.rs` behind a reference-only `src/codegen/mod.rs`, updated intra-layer imports to `super::` and `crate::util::json_schema`, adjusted `include_str!` paths in `render.rs` (`../../templates/scene.rs.forge` and `../../schemas/scene.schema.json`), and preserved `forge_scene::{context, render, scene}` via `pub use codegen::{context, render, scene};` in `src/lib.rs`.

## Adaptations from the `forge-postgres` Blueprint

- **Build-tool & BDD layers instead of `boot/`, `io_client/`, `dao/`, `manager/`, `task/`**: `forge-scene` is a build-time scene code generator and typed BDD harness — never a runtime dependency of any Forge host, with no database, SQL binding, network I/O ports, or startup registrar. Its three top-level layers map directly to its actual responsibilities in the blueprint's spirit:
  - `bdd/` (public): typed Gherkin AST, parser, voice checker, step registry, and scenario executor (`ast`, `grammar`, `voice`, `steps`, `execution`, `tests/`).
  - `codegen/` (private, flattened via `lib.rs`): build-time scene code generation pipeline (`scene`, `context`, `render`).
  - `util/` (private, flattened via `lib.rs`): dependency-light shared JSON Schema validation (`json_schema`, `tests/`), used by both `codegen::render` and feature schema verification.
- **Thin CLI binary kept in `src/bin/forge-scene.rs`**: already conforms to blueprint §1.2 (argument parsing + `forge_scene::render::render` + exit-code mapping only).
- **Crate-root `features/*.feature` and `tests/` preserved**:
  - `features/*.feature` stays flat at `features/` because 11+ dependent workspace crates (`forge-agent`, `forge-host`, `forge-studio`, `forge-ide-web-host`, `forge-design-forge`, `forge-doc-tools`, `forge-portal-release-actor`, `forge-asset-cook`, `forge-ci-verifier`, `forge-agent-driver`, `forge-services`) directly `include_str!("../../forge-scene/features/<name>.feature")` and `tests/render_golden.rs` enumerates workspace `features/` directories non-recursively.
  - Crate-root integration/BDD test binaries (`tests/bdd_*.rs`, `tests/render_golden.rs`, `tests/generated_dog.rs`, etc.) and their domain-grouped helper directories (`tests/bdd_forge_postgres_boot/`, `tests/saga_owner_control/`, `tests/jetstream_bounds/`, `tests/main_merge/`, `tests/node_mounts/`, `tests/proxy_distribution/`, `tests/proxy_git/`, `tests/saga_harness/`, etc.) remain in place so Cargo test targets and cross-target `#[path]` harness links stay intact.
- **Uniform `tests/mod.rs` wiring**: both unit-test suites under `src/` (`src/bdd/tests/` and `src/util/tests/`) use reference-only `mod.rs` files with zero `#[path]` attributes (avoiding blueprint deviation D7); codegen golden and schema/semantic rejection tests already reside in crate-root `tests/render_golden.rs`.
- **Root facade preservation without a `boot/compatibility/` shim tree**: existing public module paths (`forge_scene::bdd`, `forge_scene::context`, `forge_scene::render`, `forge_scene::scene`, `forge_scene::json_schema`) are preserved directly through `src/lib.rs` re-exports so no dependent crate or test target requires edits.

## Verification Summary

- **Reference-only roots (R1)**: audited all 6 `lib.rs` / `mod.rs` files (`src/lib.rs`, `src/bdd/mod.rs`, `src/bdd/tests/mod.rs`, `src/codegen/mod.rs`, `src/util/mod.rs`, `src/util/tests/mod.rs`). Zero `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, or `type` definitions found.
- **Tests beside their layer (R6 / D7)**: all unit tests under `src/` live in `src/bdd/tests/` and `src/util/tests/` behind reference-only `mod.rs` files; zero inline `#[test]` functions in production files and zero `#[path]` directives remain under `src/`.
- **Public API stability**: all public module paths (`bdd`, `context`, `render`, `scene`, `json_schema`) and all re-exported symbols remain unchanged. No dependent crates, examples, CLI binary, or integration tests required edits.
