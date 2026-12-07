# `forge-asset-cook` Restructuring Complete

Branch: `feature/agy`
Final code restructuring SHA: `2f6b8066b6dfe98254acc6db2d1fbad519bafa42`
Blueprint: `docs/architecture/forge-postgres-module-blueprint.md`

Note: Build and test verification (`cargo check` / `cargo test`) was intentionally omitted during this restructuring-only round per instructions.

## Final Module Layout (`src/rust/forge-asset-cook/src/`)

```text
src/
  lib.rs                   # reference-only facade (boot, cook, io_client public; model, render, util private + flat re-exports)
  bin/
    forge-asset-cook.rs    # thin CLI binary (argv parsing + boot assembly + exit-code mapping)
  boot/                    # composition root
    mod.rs                 # reference-only
    assembly.rs            # AssetCookConfig, AssetCookService, AssetCookFactory, register_asset_cook / register_asset_cook_with
    config.rs              # Config alias & BootError
    memory.rs              # #[cfg(any(test, feature = "test-doubles"))] MemoryAssetFs & MemoryRasterProcess doubles
    registration.rs        # Factories, GenericFactories, FacadeFactories, FsFactory, ProcessFactory, ServiceFactory, register*
    tests/                 # offline boot registry & factory conformance tests
      mod.rs               # reference-only
      registration.rs      # boot registration, config validation, and factory tests
  io_client/               # driven IoClient contracts, error surface, and native strategies
    mod.rs                 # reference-only
    error.rs               # CookError (single crate error enum)
    ports.rs               # AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse
    strategies/            # concrete native I/O adapters
      mod.rs               # reference-only
      fs.rs                # SystemAssetFs native filesystem adapter
      process.rs           # SystemRasterProcess & FacadeRasterProcess subprocess adapters
    tests/                 # unit tests for io_client strategies
      mod.rs               # reference-only
      process.rs           # process translation and execution tests
  model/                   # pure authored domain models and strict validators
    mod.rs                 # reference-only
    level.rs               # LevelData, SpawnData, SurfaceData, PatrolData, BodyCollider, motion timing & parsers
    recipe.rs              # Recipe, Canvas, Part, Layer, Frame, DrawOp, Hitbox, PartPose & parsers
  render/                  # pixel-art software rasterizer and illustrated SVG atlas renderer
    mod.rs                 # reference-only
    raster.rs              # Raster framebuffer, Atlas packer, export_sprites, export_steps
    illustrated/           # part-local SVG artwork composition and supersampled 4x atlas export
      mod.rs               # reference-only
      art.rs               # frame artwork painting and frame-part metadata readers
      render.rs            # build_illustrated_sheet_svg, render_sheet, export_illustrated
      xml.rs               # lightweight pure-Rust SVG XML tree, skin loader, IllustratedManifest, IllustratedSvgOutput
  cook/                    # high-level asset cooking and character showcase pipelines
    mod.rs                 # reference-only
    atlas.rs               # cook_assets pipeline (level validation, atlas cooking, atomic generation publish)
    fs_ops.rs              # internal AssetFsRequest helper wrappers for cooking pipelines
    showcase.rs            # build_character_showcase pipeline (Scout portal showcase assets)
    types.rs               # CookOptions, CookReport, CharacterShowcaseOptions, CharacterShowcaseReport, gif_delays, constants
  util/                    # dependency-light JSON, PNG, and hashing helpers
    mod.rs                 # reference-only
    json_strict.rs         # parse_unique_json, canonical_json_bytes, sha256_hex
    png.rs                 # encode_rgba_png, canonical_png, parse_png_dimensions, crc32, PNG_MAGIC
    tests/                 # low-level utility unit tests
      mod.rs               # reference-only
      png.rs               # PNG encode/canonicalize/CRC tests
```

Crate-root integration and BDD test suites under `src/rust/forge-asset-cook/tests/` (`bdd.rs`, `bdd_boot.rs`, `cli_offline.rs`, `consumer.rs`, `consumer/showcase.rs`, `offline_cli_and_cook.rs`, `ports_and_assembly_offline.rs`) remain unchanged.

## What Moved Where

1. `fecf5c065bc7f817755689ebf5d773531f504d62` — **Cook layer (`cook/`)**: extracted option/report types, constants, and `gif_delays` from `src/cook/mod.rs` into `src/cook/types.rs`, extracted internal filesystem helper wrappers into `src/cook/fs_ops.rs`, updated `src/cook/atlas.rs` and `src/cook/showcase.rs`, and reduced `src/cook/mod.rs` to reference-only declarations and re-exports.
2. `204dace655fdd5d38b5418d9a527041f922a7b6a` — **Boot layer (`boot/`)**: moved `src/assembly.rs` into `src/boot/assembly.rs`, extracted `Config` and `BootError` from `src/boot/registration.rs` into `src/boot/config.rs`, moved `src/boot/tests.rs` into `src/boot/tests/registration.rs` behind a reference-only `src/boot/tests/mod.rs`, and preserved `crate::assembly` and all root re-exports from `src/lib.rs`.
3. `eef676af2108dd6a0a94deb36e49dbf464912d35` — **I/O client layer (`io_client/`)**: moved `src/error.rs` into `src/io_client/error.rs`, split `src/ports.rs` into contract types (`src/io_client/ports.rs`) and native FS strategy (`src/io_client/strategies/fs.rs`), moved `src/process.rs` into `src/io_client/strategies/process.rs` behind `src/io_client/strategies/mod.rs`, and moved `src/process_test.rs` into `src/io_client/tests/process.rs` behind `src/io_client/tests/mod.rs`, preserving `crate::{error, ports, process}` and all root re-exports.
4. `c0a7949e891216d43ff6e0aae3649c70505fa589` — **Utility layer (`util/`)**: moved `src/json_strict.rs` and `src/png.rs` into `src/util/{json_strict,png}.rs` behind a reference-only `src/util/mod.rs`, and moved `src/png_test.rs` into `src/util/tests/png.rs` behind `src/util/tests/mod.rs` (removing the `#[path]` directive from `png.rs`), preserving `crate::{json_strict, png}` and all root re-exports.
5. `a47597caf8f79cd3fa8e98f164fab60a21ea5e47` — **Domain model layer (`model/`)**: moved `src/level.rs` and `src/recipe.rs` into `src/model/{level,recipe}.rs` behind a reference-only `src/model/mod.rs`, preserving `crate::{level, recipe}` and all root re-exports.
6. `2f6b8066b6dfe98254acc6db2d1fbad519bafa42` — **Rendering layer (`render/`)**: moved `src/illustrated/` into `src/render/illustrated/` and `src/raster.rs` into `src/render/raster.rs` behind a reference-only `src/render/mod.rs`, preserving `crate::{illustrated, raster}` and all root re-exports.

## Adaptations from the `forge-postgres` Blueprint

- **Asset-pipeline layers instead of `dao/` and `manager/`**: `forge-asset-cook` is an authored game-asset cooking, software pixel rasterization, and illustrated SVG atlas crate with no SQL or CRUD policy surface. Its six top-level modules mirror the blueprint's 3-public / 3-private layered skeleton (R2) in terms of its actual pipeline responsibilities:
  - `boot/` (public): composition root (`assembly`, `config`, `memory`, `registration`, `tests/`).
  - `io_client/` (public): driven `IoClient` contracts (`ports.rs`), single crate error enum (`error.rs`, R8), native filesystem/subprocess strategies (`strategies/{fs,process}.rs`), and strategy tests (`tests/`).
  - `cook/` (public, `task/` equivalent): high-level asset cooking (`atlas.rs`) and Scout showcase (`showcase.rs`) orchestration pipelines.
  - `model/` (private): pure authored level and pixel-recipe domain schemas, pose math, and strict validators (`level.rs`, `recipe.rs`).
  - `render/` (private): pixel-art software framebuffer/atlas export (`raster.rs`) and part-local SVG artwork composition (`illustrated/{art,render,xml}.rs`).
  - `util/` (private): dependency-light strict JSON, canonical PNG, and SHA-256 helpers (`json_strict.rs`, `png.rs`, `tests/`).
- **Uniform `tests/mod.rs` wiring**: all unit-test suites (`boot/tests/`, `io_client/tests/`, `util/tests/`) use reference-only `mod.rs` declarations with zero `#[path]` attributes (avoiding blueprint deviation D7).
- **Root facade preservation without a `boot/compatibility/` shim tree**: previously top-level public modules (`assembly`, `error`, `ports`, `process`, `json_strict`, `png`, `level`, `recipe`, `illustrated`, `raster`) and all flattened symbols are preserved directly through `src/lib.rs` re-exports from their owning layers so external callers and integration tests need no edits.

## Verification Summary

- **Reference-only roots (R1)**: audited all 12 `lib.rs` / `mod.rs` files (`src/lib.rs`, `src/boot/mod.rs`, `src/boot/tests/mod.rs`, `src/cook/mod.rs`, `src/io_client/mod.rs`, `src/io_client/strategies/mod.rs`, `src/io_client/tests/mod.rs`, `src/model/mod.rs`, `src/render/mod.rs`, `src/render/illustrated/mod.rs`, `src/util/mod.rs`, `src/util/tests/mod.rs`). Zero `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, or `type` definitions found.
- **Tests beside their layer (R6 / D7)**: all unit tests live under `src/boot/tests/`, `src/io_client/tests/`, and `src/util/tests/` behind reference-only `mod.rs` files; zero inline `#[test]` functions in production files and zero `#[path]` directives remain under `src/`.
- **Public API stability**: all public module paths (`boot`, `cook`, `io_client`, `assembly`, `error`, `ports`, `process`, `json_strict`, `png`, `level`, `recipe`, `illustrated`, `raster`), `boot::memory` doubles, and flattened root re-exports remain intact. No dependent crates or crate-root tests required edits.
