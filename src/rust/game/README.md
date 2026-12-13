# Game workspace

The game set separates deterministic mechanics, offline asset cooking and
browser-hosted playtesting. Titles supply their own rules, authored levels,
entity data, inputs, animations and asset catalogs. The reusable crates do
not define a particular game.

Source baseline: [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
Reviewed manifests, public exports and selected implementation paths.

## Packages and dependency boundaries

| Package | Responsibility | Normal Forge dependencies |
| --- | --- | --- |
| [forge-game-engine](forge-game-engine/src/lib.rs) | Fixed-step simulation, entities, animation and tile physics | None |
| [forge-asset-pipeline](forge-asset-pipeline/src/lib.rs) | Recipe parsing, raster/SVG export, content-addressed cooking and publication | forge-core, forge-clients (process) |
| [forge-playtest-web](forge-playtest-web/src/lib.rs) | Snapshot/replay protocols, browser emitters and WASM host | forge-ui, forge-ui-web; forge-game-engine on wasm32 |

The asset pipeline is not a normal dependency of the playtest runtime:
their integration is through cooked asset contracts. The playtest package
uses the asset pipeline, engine, core and forge-scene as development
dependencies. The engine uses the standard library despite having no
Cargo dependencies.

forge-asset-pipeline exposes test-doubles; forge-playtest-web has an empty
default feature set and build-assets enables forge-ui-web/build-assets.
Its runtime module and Host/PlaytestGame exports are available on wasm32
or in crate tests, not ordinary native library builds.

## forge-game-engine

| Module | Public API | Responsibility |
| --- | --- | --- |
| [clock](forge-game-engine/src/clock.rs) | FixedClock, TickBudget, Event, TraceRecord | Integer 60 Hz timing and observation records |
| [entity](forge-game-engine/src/entity.rs) | EntityTable, Handle, InsertError | Fixed-capacity entity storage and stale-handle rejection |
| [animation](forge-game-engine/src/animation.rs) | ClipTable, ClipCursor | Title-defined frame timing and playback |
| [physics](forge-game-engine/src/physics/mod.rs) | Character, CharacterTuning, MotionInput, MotionFrame, MotionPhase, Horizontal, TileGrid, Collider, Vector, Contacts, Contact, Normal, TILE, sweep_tiles, cast_ray, cast_room_ray | Fixed-point character motion and collision queries |
| [queries](forge-game-engine/src/queries.rs) | collision_bodies, phantom_overlap, PhantomHits, cast_ray | Filtered read-only entity queries |

The crate root also exports Ring and GameSimulation. GameSimulation defines
an associated Copy input, tick() and replay_tick(input). The contract
requires a rejected replay record to leave simulation unchanged; title
implementations must uphold that behavior.

### Timing and identity

FixedClock accumulates elapsed microseconds using integer arithmetic at
60 ticks per second. advance returns at most four ticks and reports
discarded whole ticks separately. Fractional progress is retained in
millionths of a tick. clear resets the fraction. The clock is not a
scheduler and does not execute simulation ticks itself.

EntityTable holds 256 slots, rejects duplicate live authored keys and
returns handles scoped by epoch, slot and generation. get/get_mut reject
stale handles; despawn increments the generation and retires a slot on
generation overflow. Titles own epoch selection and authored keys.

ClipTable validates an inclusive frame range and durations of 1–60,000 ms.
advance consumes one 60 Hz tick, retains fractional timing and either
loops or holds the last frame.

### Physics and coordinate conventions

[Geometry](forge-game-engine/src/physics/geometry.rs) uses signed Q16,
65,536 units per tile, X rightward and Y downward. TileGrid supplies
dimensions and solidity; the solver treats the exterior as solid.
Collider::new creates a foot-anchored AABB; from_edges accepts cooked
pivot-relative edges with dimensions bounded to four tiles. Overlap
requires positive area, not touching faces. Contact records include
normal, impact fraction, speed, penetration and first-seen tick.

phantom_overlap returns up to eight overlapping bodies ordered by squared
center distance and stable ID, reporting dropped hits. The title selects
collision candidates through collision_bodies. These are reusable mechanics,
not a complete title-specific collision policy.

Example of the clock contract:

```rust
use forge_game_engine::FixedClock;
let mut clock = FixedClock::default();
let budget = clock.advance(100_000);
assert_eq!(budget.ticks, 4);
assert_eq!(budget.dropped, 2);
```

## forge-asset-pipeline

| API family | Responsibility |
| --- | --- |
| Recipe, Canvas, Layer, Part, Frame, Hitbox, DrawOp, PartPose | Authored recipe model |
| parse_recipe_json, frame_hitboxes, frame_poses, part_poses, visible_layers | Parse and project recipe data |
| export_sprites, export_steps, export_illustrated, build_illustrated_sheet_svg | Raster and illustrated export |
| Atlas, Raster, SpriteExport, StepsExport, IllustratedManifest | Export results |
| AssetId, AssetManifest, AtlasSpec, CookPlan, CookProfile, CookOptions, CookReport | Stable identities, title policy and cooking contract |
| AssetFsRequest/Response, RasterProcRequest/Response, CookError | Injected filesystem and process boundaries |
| SystemAssetFs, SystemRasterProcess, FacadeRasterProcess | Concrete I/O strategies |
| canonical_json_bytes, parse_unique_json, canonical_png, encode_rgba_png, parse_png_dimensions, sha256_hex | Serialization, image and digest utilities |

### Composition

[boot/assembly](forge-asset-pipeline/src/boot/assembly.rs) exports
register_asset_cook, register_asset_cook_with, AssetCookConfig,
AssetCookFactory, AssetCookFactories, GenericAssetCookFactories and
AssetCookService. Registration stages typed factories without executing
a cook. Configuration defaults to repository root "." and scale 4;
validation rejects empty root and scales outside 1–8.

AssetCookService accepts injected filesystem and raster process IoClients.
read_recipe reads UTF-8 recipe bytes through the filesystem port and parses
them. Export methods write generated outputs through the selected port.
A configured root is not by itself proof of filesystem confinement.

### Cooking and publication

[CookProfile](forge-asset-pipeline/src/cook/plan.rs) is the title extension
point: read_level interprets authored levels, prepare_recipe and atlas_fields
supply metadata, and cache_settings supplies title-specific cache inputs.
CookPlan combines the profile, format version and atlas specification.
AssetId accepts 1–64 lowercase ASCII letters/digits/hyphens, starting
with a lowercase letter. AssetManifest uses stable IDs and canonical JSON.

[cook_assets](forge-asset-pipeline/src/cook/atlas.rs) accepts the injected
ports, plan and CookOptions. It validates distinct atlas/image IDs and scale,
requires 1–64 authored JSON levels, checks level identity and atlas
references, prepares a temporary generation, and optionally reuses cached
atlas outputs unless clean is requested. It builds a manifest with content
digests and dependency declarations, cooked levels, atlas files and
cook-state.json. The generation directory is checked against symlinks.
CookOptions selects output, levels, recipe, skin, optional archive and clean
mode; CookReport returns entry count, generation ID and atlas reuse status.

The publication contract is generation-based; it is not a deployment
receipt. Consumers must verify the selected manifest and asset bytes.

## forge-playtest-web

The public portable modules are wire and replay. With build-assets enabled,
[browser](forge-playtest-web/src/browser/mod.rs) exposes javascript,
config, worker and Endpoint for generated canvas playback, controls,
debugger, replay and bounded worker I/O. The caller supplies title-specific
bindings, visuals and endpoints. WASM_ROUTE is /playtest/game.wasm.

### Wire records

[wire](forge-playtest-web/src/wire.rs) defines fixed-layout little-endian
records, not arbitrary JSON snapshots. Snapshot, Entity, Event, Trace and
TraceRecord describe the published state. snapshot writes into a caller
supplied fixed-size buffer, clearing it first.

| Record | Capacity / convention |
| --- | --- |
| Board | 64 × 64 cells |
| Entity | 256 records, 20 bytes each |
| Event | 64 records, 16 bytes each |
| Trace | 512 records, 16 bytes each |

The snapshot starts with FGS1 and version 1. Board rows are Y-down;
entity positions and event tiles are Y-up, and entity positions use
eight fractional bits. This differs from engine Q16 geometry; title
projection must convert coordinates explicitly. The wire writer is a
projection boundary, not a complete validation of arbitrary title state.

### Replay

[replay](forge-playtest-web/src/replay.rs) provides Session<Input>, a
version-1 run-length encoded journal. record coalesces identical effective
inputs and requires contiguous ticks; invalid sequence or exhaustion marks
the session incomplete. The journal limits are 36,000 ticks, 128 segments
and 2 MiB serialized bytes. activate records level transitions with a
manifest digest; a missing digest marks the session incomplete. restart
records a restart boundary. A replay is tied to effective inputs, level
identity and epoch, not just raw browser key events.

### WASM host and asset admission

[runtime](forge-playtest-web/src/runtime/mod.rs) exposes Host and
PlaytestGame, which extends GameSimulation with title-specific Level and
ReplayInput types, static ASSETS and CLIPS, level decoding, simulation
construction, input, stepping, trace and snapshot/pose/collision publication.

[Host implementation](forge-playtest-web/src/runtime/abi.rs) owns the
simulation, fixed publication buffers, asset loader, replay journal and
separate replay view. Browser code reads producer-owned buffers and fills
bounded uploads rather than supplying arbitrary memory addresses.

[AssetBinding](forge-playtest-web/src/runtime/asset.rs) declares name, role,
path, required and optional dependencies and byte limit. AssetRole includes
Manifest, Level, Atlas and Image. AssetSlotId indexes the title catalog.
Manifest decoding checks version, catalog membership, paths, kinds and
dependency lists. Asset acceptance checks request/slot identity and verifies
bytes against the selected manifest before level admission. Digest matching
does not independently establish publisher trust.

## End-to-end integration

1. A title supplies recipe, levels, asset IDs and CookProfile.
2. The asset pipeline generates and publishes a content-addressed generation.
3. The title compiles its PlaytestGame implementation into WASM.
4. The browser adapter transports selected cooked bytes; the Rust host
   validates catalog and digest bindings before accepting them.
5. The title applies effective input at fixed simulation ticks and projects
   snapshots, poses, collision and trace data into bounded wire buffers.
6. The browser paints the projection and sends typed controls; replay
   captures effective inputs and transition identity.

## Verification

From the repository root:

```bash
cargo test --manifest-path src/rust/game/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/game/Cargo.toml --locked -p forge-game-engine
cargo test --manifest-path src/rust/game/Cargo.toml --locked -p forge-asset-pipeline --features test-doubles --test bdd_boot
cargo test --manifest-path src/rust/game/Cargo.toml --locked -p forge-playtest-web --features build-assets
```

The engine entity tests exercise stale handles and generation retirement.
Asset boot BDD is explicitly feature-gated in its manifest. Native playtest
tests compile the runtime through cfg(test); a real title WASM build and
browser journey are separate verification obligations. Commands above
identify verification entry points, not executed test receipts.
