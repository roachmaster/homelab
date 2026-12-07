# `forge-macros` Restructuring Complete

Branch: `feature/agy`
Final code restructuring SHA: `2b86f4ef9b05503688c43cfe727aa2b53b42c867`
Blueprint: `docs/architecture/forge-postgres-module-blueprint.md`

Note: Build and test verification (`cargo check` / `cargo test`) was intentionally omitted during this restructuring-only round per instructions.

## Final Module Layout (`src/rust/forge-macros/src/`)

```text
src/
  lib.rs                   # crate facade + compiler-mandated thin #[proc_macro] entry point
  expand/                  # private compile-time macro expansion pipeline
    mod.rs                 # reference-only
    args.rs                # MacroArgs, syn::parse::Parse impl, non_empty_path
    pipeline.rs            # render_template, expand (YAML decode -> forge_template::render -> syn check -> quote)
    workspace.rs           # find_workspace_root, has_workspace_table, read_utf8
  yaml/                    # private pure YAML decoding into forge_template values and schemas
    mod.rs                 # reference-only
    helpers.rs             # mapping_to_btree, expect_string_key, reject_extra_keys, yaml_kind
    schema.rs              # parse_schema and recursive Schema/Field conversion
    value.rs               # parse_value and recursive Value conversion
    tests/                 # uniform mod.rs unit test suite beside yaml/
      mod.rs               # reference-only
      decode.rs            # unit tests for YAML value and schema decoding
```

Crate-root integration and trybuild compile-fail tests remain unchanged under `src/rust/forge-macros/tests/` (`render_fixture.rs`, `compile_fail.rs`, `fixtures/`, `ui/`).

## What Moved Where

1. `7d41ae934ffe97260e8bd219a9d2c27d103176bf` — **YAML decoding layer (`yaml/`)**: split `src/yaml.rs` into `src/yaml/{helpers,schema,value}.rs` with reference-only `src/yaml/mod.rs`, and moved `src/yaml_test.rs` into `src/yaml/tests/decode.rs` wired through reference-only `src/yaml/tests/mod.rs`.
2. `2b86f4ef9b05503688c43cfe727aa2b53b42c867` — **Expansion layer (`expand/`)**: split `src/expand.rs` into `src/expand/{args,workspace,pipeline}.rs` with reference-only `src/expand/mod.rs`, and documented the thin `#[proc_macro]` crate-root forwarding wrapper in `src/lib.rs`.

## Adaptations from the `forge-postgres` Blueprint

- **Rust `#[proc_macro]` root constraint in `src/lib.rs`**: `forge-macros` is a `proc-macro = true` crate. Rust requires every `#[proc_macro]` function to be defined directly at the crate root (`src/lib.rs`) and forbids re-exporting a `#[proc_macro]` from a submodule. Accordingly, `src/lib.rs` declares only `mod expand;` and `mod yaml;` plus the single 3-line forwarding entry point `pub fn render_template(input: proc_macro::TokenStream) -> proc_macro::TokenStream`, keeping all parsing, I/O, decoding, validation, and code generation in submodules.
- **No `boot/`, `dao/`, `manager/`, `task/`, or `io_client/` directories**: `forge-macros` is a small compile-time proc-macro crate with no runtime registration, database, or socket I/O. The blueprint's separation of concerns is adapted to two private top-level layers:
  - `yaml/` — pure data/schema decoding with zero `syn`/`proc_macro2`/filesystem dependencies.
  - `expand/` — separates pure `syn` macro-argument parsing (`args.rs`), compile-time `CARGO_MANIFEST_DIR` workspace resolution and UTF-8 file reads (`workspace.rs`), and the rendering/validation pipeline (`pipeline.rs`).
- **Uniform `tests/mod.rs` wiring**: unit tests for `yaml/` live under `src/yaml/tests/` with a reference-only `mod.rs` (avoiding blueprint deviation D7). End-to-end macro expansion and trybuild compile-fail coverage remain in crate-root `tests/`.

## Verification Summary

- **Reference-only roots (R1)**: audited all 4 root files (`src/lib.rs`, `src/expand/mod.rs`, `src/yaml/mod.rs`, `src/yaml/tests/mod.rs`). Zero `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, or `type` definitions appear in any `mod.rs`; the sole item in `src/lib.rs` is the compiler-mandated 1-line `#[proc_macro] pub fn render_template` forwarder.
- **Public API stability**: `forge_macros::render_template!` preserves its exact name, call signature, and diagnostics. No dependent crates required edits.
- **No inline tests in production files**: verified all `#[test]` items under `src/` reside exclusively in `src/yaml/tests/decode.rs`.
