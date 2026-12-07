# `forge-ide-web` Reorganization Summary

Branch: `feature/agy`
Final restructuring commit SHA: `695adaef9d486180f4c12b2f242e61af6a6789b1`
Blueprint reference: `docs/architecture/forge-postgres-module-blueprint.md`

## Commits & What Moved Where

1. **`104746b88a541d4ac900ff51c9cca1cddb6eba1e`** — `refactor(forge-ide-web): make generate/mod.rs reference-only by splitting assets and transport`
   - Extracted `AssetConfig`, `AssetFactory`, `AssetError`, `AssetBundle`, `register_assets`, and `render_asset` from `src/generate/mod.rs` into `src/generate/assets.rs`.
   - Extracted `HeaderBinding`, `RequestBinding`, `RequestPolicy`, `TimerBinding`, and `Transport` from `src/generate/mod.rs` into `src/generate/transport.rs`.
   - Updated `src/generate/css.rs` to import `render_asset` from `super::assets::render_asset`.
   - Left `src/generate/mod.rs` as module declarations and `pub use` re-exports preserving all public paths under `forge_ide_web::generate::*`.

2. **`5168d31172051a5d840d1cae53eaa92c9c2adc4c`** — `refactor(forge-ide-web): make generate/javascript/mod.rs reference-only`
   - Extracted `main_js()` from `src/generate/javascript/mod.rs` into `src/generate/javascript/main_script.rs`.
   - Left `src/generate/javascript/mod.rs` with `mod` declarations and `pub(crate) use` re-exports (`main_js`, `WORKER`).

3. **`114431fa32deee6b802c053d4244f13753fac525`** — `refactor(forge-ide-web): split generate/application into reference-only mod.rs`
   - Replaced `src/generate/application.rs` with a directory module `src/generate/application/` and a reference-only `src/generate/application/mod.rs`.
   - Split authored IDE declarations into `document.rs` (`ide_document`), `transport.rs` (`ide_transport`), and `theme.rs` (`IDE_THEME`), alongside existing `cicd.rs`, `delivery.rs`, and `external_agents.rs`.
   - Preserved all public paths under `forge_ide_web::generate::application::{ide_document, ide_transport, IDE_THEME}`.

4. **`c0df5039540bde37ccd11d194b46b7dff8723c94`** — `refactor(forge-ide-web): group playtest modules under src/playtest with reference-only mod.rs`
   - Grouped the six flat `src/playtest*.rs` files under `src/playtest/`:
     - `src/playtest.rs` → `src/playtest/abi.rs`
     - `src/playtest_asset.rs` → `src/playtest/asset.rs`
     - `src/playtest_collision.rs` → `src/playtest/collision.rs`
     - `src/playtest_level.rs` → `src/playtest/level.rs`
     - `src/playtest_replay.rs` → `src/playtest/replay.rs`
     - `src/playtest_wire.rs` → `src/playtest/wire.rs`
   - Added reference-only `src/playtest/mod.rs` and removed the extra `mod playtest_wire;` declaration from `src/lib.rs` (preserving all `#[no_mangle] pub extern "C"` WASM exports).

5. **`695adaef9d486180f4c12b2f242e61af6a6789b1`** — `refactor(forge-ide-web): move html unit tests into generate/tests with reference-only mod.rs`
   - Moved `src/generate/html_test.rs` → `src/generate/tests/html.rs` and updated its imports to `crate::generate::{application::ide_document, html::emit, Component, Document}`.
   - Added reference-only `src/generate/tests/mod.rs` declaring `mod html;`.
   - Declared `#[cfg(test)] mod tests;` in `src/generate/mod.rs` and removed the leaf `#[cfg(test)] #[path = "html_test.rs"] mod tests;` block from `src/generate/html.rs`.

## Final Source Layout

```text
src/rust/forge-ide-web/src/
  lib.rs                         # reference-only facade (playtest, wasm, generate)
  bin/
    forge-ui-assets.rs           # thin build-boundary binary (argv + file I/O + exit codes)
  generate/                      # opt-in native asset generation (feature = "build-assets")
    mod.rs                       # reference-only facade + pub use re-exports
    assets.rs                    # AssetConfig, AssetError, AssetBundle, AssetFactory, register_assets
    component.rs                 # typed Component, Document, validation, component! macro
    css.rs                       # CSS stylesheet emitter
    html.rs                      # semantic HTML emitter
    theme.rs                     # YAML theme parser & validation
    transport.rs                 # Transport, HeaderBinding, RequestBinding, RequestPolicy, TimerBinding
    application/                 # authored IDE UI declarations
      mod.rs                     # reference-only facade
      cicd.rs
      delivery.rs
      document.rs
      external_agents.rs
      theme.rs
      transport.rs
    javascript/                  # reusable browser-control & worker JS emitters
      mod.rs                     # reference-only facade
      main_dom.rs
      main_runtime.rs
      main_script.rs
      worker.rs
    tests/                       # unit tests beside the generate layer
      mod.rs                     # reference-only test root
      html.rs
  playtest/                      # wasm32 local playtest room subsystem
    mod.rs                       # reference-only facade
    abi.rs
    asset.rs
    collision.rs
    level.rs
    replay.rs
    wire.rs
  wasm.rs                        # wasm32 worker-only UI ABI (single cohesive leaf module)
```

## Reference-Only Audit (Blueprint R1)

All 6 `lib.rs` / `mod.rs` files verified to contain only `//!` doc comments, `mod` declarations, and `use` re-exports (0 `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, `type`, or `macro_rules!` definitions):

- `src/lib.rs` — CLEAN
- `src/generate/mod.rs` — CLEAN
- `src/generate/application/mod.rs` — CLEAN
- `src/generate/javascript/mod.rs` — CLEAN
- `src/generate/tests/mod.rs` — CLEAN
- `src/playtest/mod.rs` — CLEAN

## Public Path Stability

All public symbols and exports remain at their original paths with no dependent edits required:

- `forge_ide_web::component!` (macro exported at crate root)
- `forge_ide_web::generate::{register_assets, AssetBundle, AssetConfig, AssetError, AssetFactory, ButtonEmphasis, Component, Document, HeaderBinding, ListDetailNavigation, PanePosition, PortalDocument, RequestBinding, RequestPolicy, TextStyle, Theme, TimerBinding, Transport}`
- `forge_ide_web::generate::application::{ide_document, ide_transport, IDE_THEME}`
- All `wasm32` `#[no_mangle] pub extern "C"` exports in `src/wasm.rs` and `src/playtest/abi.rs`

## Adaptations from the `forge-postgres` Blueprint

- **No `boot/`, `dao/`, `io_client/`, `manager/`, `task/`, or `util/` directories:** `forge-ide-web` is a dual-target browser WASM ABI + native static asset generator crate, not a boot-managed database adapter. Forcing persistence/host layers onto it would obscure ownership. Instead, top-level modules group by its three real subsystems (`generate/`, `playtest/`, `wasm.rs`) plus `bin/forge-ui-assets.rs` for the thin CLI entry point (matching blueprint §1.2).
- **`src/wasm.rs` kept as a single leaf file:** The worker-only UI ABI is 135 lines with one cohesive responsibility (five `extern "C"` exports over a single `RefCell<State>`). Wrapping a single leaf file in a 1-child `wasm/` directory would add indirection without clarity.
- **Unified `tests/mod.rs` wiring (resolving blueprint D7):** Unit tests for `generate/` now live in `src/generate/tests/` with a reference-only `mod.rs` declared from `src/generate/mod.rs`, eliminating the leaf-file `#[path = "html_test.rs"]` pattern (blueprint §1.12a / D7). Crate-root integration and browser/WASM tests remain in `tests/` outside `src/` (blueprint §3).
- **Build verification deferred:** Per the restructuring round instructions, `cargo check` / `cargo test` were not run in this round and will be verified separately after the round.
