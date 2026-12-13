# Applications workspace

Portal, Studio and Scout are application-specific consumers of Forge's reusable
UI, IDE, persistence and game capabilities. They own application models,
composition and policy rather than duplicating generic transport or simulation
infrastructure.

Source baseline: [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
Reviewed manifests, public exports and selected implementations; this is not
a live deployment inventory.

## Packages and features

| Package | Purpose | Forge dependencies |
| --- | --- | --- |
| [forge-portal-web](forge-portal-web/src/lib.rs) | Portal IDE browser model, native host and asset generation | forge-ui, forge-ui-web, forge-macros; optional core, clients, web-host, IDE, remote, remote-https, Studio and playtest-web |
| [forge-studio](forge-studio/src/lib.rs) | Private game build control, signed previews, build worker and UI | forge-core, forge-ui, forge-ui-web; optional postgres and clients |
| [forge-game-scout](forge-game-scout/src/lib.rs) | Scout title rules, levels, simulation and optional asset cooking/playtest | forge-game-engine; optional asset-pipeline, core and playtest-web |

All three default feature sets are empty. Portal and Scout declare rlib and
cdylib outputs. Studio declares a studio_worker cdylib example.

| Package | Feature | Effect |
| --- | --- | --- |
| Portal | host | Native HTTP host, remote IDE clients and relays |
| Portal | studio-mount | Host plus Studio relay and build dependency |
| Portal | playtest-mount | Host plus playtest integration and build dependency |
| Portal | build-assets | Native UI asset generation |
| Portal | test-doubles | Host test seams |
| Studio | relay | Loopback Studio relay |
| Studio | server | Relay, PostgreSQL, process and signing dependencies |
| Studio | build-assets | Declarative UI asset generation |
| Studio | test-doubles | Test seams |
| Scout | cook | Title-specific asset pipeline integration |
| Scout | playtest-wasm | Playtest integration, with runtime entrypoint on wasm32 |

See [Portal manifest](forge-portal-web/Cargo.toml), [Studio manifest](forge-studio/Cargo.toml)
and [Scout manifest](forge-game-scout/Cargo.toml). Development and build
dependencies must not be confused with normal runtime dependencies.

## forge-portal-web

Portal owns its routes, document declarations, editor hooks, leave
confirmation, workspace checkpoints and instance-local browser state.
Generic emitters and worker ABI plumbing belong to forge-ui-web.

| Public surface | Responsibility |
| --- | --- |
| [model](forge-portal-web/src/model/mod.rs) | UiModel, Output, Phase, name_label |
| [protocol](forge-portal-web/src/protocol/mod.rs) | Portable browser conversation, work and usage contracts |
| view, shape | Presentation and shape projections |
| validate_catalog, validate_report, UiError | Catalog/report acceptance and errors |
| WasmWorkerCell, export_wasm_worker, RenderView, WasmModel | Re-exported worker contracts |
| [generate](forge-portal-web/src/generate/mod.rs) | Optional asset declarations, PortalDocument alias, component macro shim |
| [boot](forge-portal-web/src/boot/mod.rs) | Host configuration, registration, factories and assembly |
| [service](forge-portal-web/src/service/mod.rs) | Host, HostFactory, InspectionPort, project_report |
| ChatConfig, McpPresenceConfig, UsageConfig, WorkConfig, WorkMode | Host relay configuration |
| StudioConfig | Studio mount configuration |

### Browser state and trust

[UiModel](forge-portal-web/src/model/state.rs) owns catalog, workbench,
editor/write state, Agents state, source selection, bookmarks, filters,
paging and request/navigation revisions. Phase distinguishes Unpaired,
Pairing, Idle, Loading, Ready, Partial, Failed and Cancelled. Output carries
protocol version, view, effects, error, optional workspace snapshot and
navigation metadata.

The model is neither authentication authority nor an idempotency store.
Browser IDs address bounded views, not native paths or executable names.
The host independently authorizes requests. A rendered success state
does not establish durable workflow completion.

### Host composition and remote operations

Boot exports register/register_with, assemble, register_host,
HostConfig, HostLimits, NodeConfig, SessionAuth, HostError, BootError,
ServiceHostFactory, AssetsRootFactory and typed inspection, relay and
asset requests/responses. Registration is effect-free; selected host
construction and serving are separate operations.

[InspectionPort](forge-portal-web/src/service/inspection.rs) exposes inspect,
source and managed_write. The latter two default to Forbidden, so legacy
inspection implementations do not automatically acquire source or write
authority. RemotePorts composes typed IDE inspection/source tasks and a
managed-write client. Implementations must preserve target, correlation,
expiry and report validation.

Portal uses the reusable web host for native serving and session mechanics,
and the IDE workspace for remote inspection and managed edits. Work and
usage relays are not replacements for downstream durable admission.
Studio and playtest mounts are opt-in.

### Asset generation

The generate module re-exports generic Document, Component, SiteRoute,
Theme, Transport, RequestBinding, RequestPolicy, TimerBinding,
WorkspaceCheckpoint and asset factory APIs. PortalDocument is a
compatibility alias for SiteRoute. Portal-specific Home, Design and
AutonomousAgents routes and hooks live in generate::application.
The component macro delegates generic declarations to forge-ui-web.

## forge-studio

Studio owns private game-project build admission, attempt fencing, artifact
production and signed static previews. Its persistence uses the forge_game
schema and Studio-specific database roles.

| Public surface | Responsibility |
| --- | --- |
| [service](forge-studio/src/service/mod.rs) | alias_ok, build_id_ok, intent_ok, revision_ok, Rejected, parse_strict_json; server-only Catalog, Project, PROFILE, Service |
| [store](forge-studio/src/store/mod.rs) | StudioStoreRequest/Response, BuildRow, EventRow, StoreError; server-only Store, PgStudioStoreClient, LEASE_SECONDS, MAX_ATTEMPTS |
| [boot](forge-studio/src/boot/mod.rs) | Config, BootError, register_with, ArtifactFactory, GenericFactories, typed artifact/store requests; server-only register, StoreFactory, assemble_store |
| [artifact](forge-studio/src/artifact/mod.rs) | Asset path/type policy, preview serving; server-only archive/build/publish/sign operations |
| [relay](forge-studio/src/relay/mod.rs) | StudioConfig, StudioRelay, StudioRelayFactory, ProjectGrant, LoopbackHttpTransport, typed transport and rejection |
| [ui](forge-studio/src/ui/mod.rs) | StudioModel, StudioWorkerCell, StudioAction/Event/Effect, StudioCheckpoint, StudioProject, StudioBuild and asset generation |

### Store and admission

[StudioStoreRequest](forge-studio/src/store/client.rs) is a closed operation
sum: Submit, Status, Cancel, Claim, Renew and Finish. Submit binds project,
revision, profile, intent, build limit, approved revision and source recipe.
Renew and Finish carry the claimed BuildRow. Responses distinguish optional
build data and lease-update results.

Under server, PgStudioStoreClient wraps Store and can receive a
DatabaseSessionFactory. Persistence uses forge_game.builds and
forge_game.build_events, role-scoped forge_studio_api and
forge_studio_worker access and short-lived transactions. Studio build
receipts are distinct from coding-work publication receipts.

### Artifact and preview boundary

Artifact construction consumes approved pinned Git revisions. The module
implements tar reading and stored ZIP handling; it is not a generic archive
execution service. Server-only exports include archive_request,
read_archive_with, build, build_from_archive, publish, read_artifact,
sign and valid_signature.

[Limits](forge-studio/src/artifact/limits.rs) declare:

| Resource | Bound |
| --- | --- |
| Artifact | 16 MiB |
| Archive | 17 MiB |
| Entries | 256 |
| Build time | 20 seconds |
| Signed link lifetime | 900 seconds |
| Asset path | 240 bytes, components at most 64 bytes |

path_ok restricts component characters and leading characters; content_type
uses a closed suffix mapping. The preview CSP restricts scripts, workers
and connections to self, denies framing, forms and objects, and permits
WASM evaluation. Signed links and path validation do not replace project
admission or secret custody.

### UI and relay

StudioModel is a pure RenderView/WasmModel implementation. StudioWorkerCell
adapts the shared worker ABI. build-assets exposes studio_document,
studio_transport, studio_mount, register_studio_assets, build_studio_bundle
and render_studio_shell, plus asset/checkpoint/theme constants.

Portal selects the relay feature to use StudioRelayFactory; the server
feature also enables relay. ProjectGrant and bounded transport requests
are separate from the database worker's execution authority.

## forge-game-scout

Scout owns title-specific key/exit objectives, patrols, levels, character
clips and collision selection. It consumes forge-game-engine rather than
implementing a second generic simulation engine.

| Public surface | Responsibility |
| --- | --- |
| Room, Action, EffectiveInput, Cell, Status (RoomStatus alias), Event, TraceRecord | Title simulation and observations |
| Level, LevelSpec, LevelId, LevelMode, LevelError, SpawnSpec, SpawnKind, PatrolSpec, SurfaceSpec | Authored level contracts |
| EntityView, ScoutKind, AnimationTiming, PlayerPose | Title entity and animation projections |
| CollisionFilter, CollisionTargets, PhantomHits, physics | Collision queries and shared engine re-export |
| GameSimulation implementation for Room | Effective-input replay contract |
| [cook](forge-game-scout/src/cook/mod.rs) | PLAN, level parsing, motion timing, collider metadata and character showcase |

### Simulation ownership

[Room](forge-game-scout/src/room/state.rs) owns an independent level,
entity table, player/key/exit/guard handles, optional platform character,
animation, status, epoch, tick, FixedClock, input buffer and bounded
event/trace rings. Room::new selects the built-in level; from_validated
accepts a validated level and masks trace channels. restart rebuilds under
a fresh epoch; epoch exhaustion leaves the final run intact.

[Simulation](forge-game-scout/src/room/simulation.rs) exposes input,
advance, advance_observed, step_one_tick, step_observed and replay_tick.
Input queues edges for the next tick; jump is accepted only when a
platform character exists. advance consumes up to four 60 Hz ticks,
reports dropped debt and observes effective input in order. Single-step
bypasses wall-time accumulation. Replay applies recorded effective input
rather than device edges and rejects incompatible state/mode records.
The title owns no display, device or platform clock.

### Asset and playtest integration

Scout's CookPlan selects scout-atlas and scout-atlas-image, scale 4,
format version forge-asset-cook-v1. Its CookProfile parses title levels,
derives motion timing, normalizes jump recipe data and attaches collider
metadata. Cache settings include jump_root=physics. The generic asset
pipeline performs cooking and generation publication.

The cook module exports parse_level_json, body_collider, motion_timing,
normalize_jump, LevelData and associated DTOs, plus
build_character_showcase and showcase options/report. The playtest-wasm
feature enables the title's WASM adapter on wasm32; the shared playtest
crate owns browser wire and host mechanics.

## Executables and build targets

| Package | Target | Required feature |
| --- | --- | --- |
| Portal | forge-ide-web-host | host |
| Portal | forge-ui-assets | build-assets |
| Portal | forge-portal-assets | build-assets |
| Studio | forge-studio | server |
| Scout | forge-scout-cook | cook |

Portal also declares loopback_fixture with host, studio-mount and
playtest-mount; Studio declares the studio_worker cdylib example.
Native asset generation, WASM compilation and host serving are distinct
build/activation steps.

## Verification

From the repository root:

```bash
cargo test --manifest-path src/rust/applications/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/applications/Cargo.toml --locked -p forge-portal-web --features host,studio-mount,playtest-mount,test-doubles --test bdd_boot --test consumer
cargo test --manifest-path src/rust/applications/Cargo.toml --locked -p forge-studio --features server,test-doubles --test bdd_boot
cargo test --manifest-path src/rust/applications/Cargo.toml --locked -p forge-game-scout --features cook --test cook_bdd --test cook_consumer
cargo build --manifest-path src/rust/applications/Cargo.toml --locked -p forge-game-scout --target wasm32-unknown-unknown --features playtest-wasm --lib
```

Named test targets are declared in the manifests. Browser journeys, actual
WASM assets, signed preview serving, remote authorization, PostgreSQL
transactions and installed service health need separate matching evidence.
Commands are verification entry points, not executed receipts.
