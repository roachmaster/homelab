# Forge Wave 1A Part 4 — Studio Compartment (`src/rust/studio/`) Migration

- **Branch:** `feature/agy`
- **Base revision (`origin/main`):** `a6f6d98589b3fa43bf72c8701f62a76234afa533`
- **Steps 1–2 merged base (`origin/feature/agy`):** `48416be4a2c0fbf7550b8cf3fcaf095fc3ea5de9`
- **Scope:** Wave 1A part 4 — relocate `forge-studio` into `src/rust/studio/forge-studio` with a `default` / `server` feature split (Step 1), move `StudioRelay` into `studio/forge-studio` under `server` (Step 2), replace the handwritten `portal/forge-ide-web-host/src/design/studio.rs` browser controller with a declarative `forge-ui` `ViewModel` + `forge-ui-web` page in `studio/forge-studio` and delete `design/studio.rs` (Step 3), route `studio/forge-studio`'s `store/` persistence through `forge-postgres` under `server` (Step 4), and record completion in this marker file (Step 5).
- **Out-of-scope / untouched:** `GEMINI.md`, `docs/architecture/`, `AGENT_WORK.md`, `dep_policy.yaml`, `src/rust/forge-postgres/`, `src/rust/game/`, `src/rust/games/`, and `src/rust/portal/forge-portal-web/` playtest-mount wiring (Wave 2).
- **Build/test policy for this round:** Restructure only — **no `cargo build` or `cargo test` was executed in this round** (per standing instruction). All public paths are preserved via re-exports where callers exist.

---

## Steps 1–2 summary (as merged into base)

### Step 1 — Move `forge-studio` into `src/rust/studio/` and split `server` feature (`1ad6a6ac8`)

- Relocated `src/rust/forge-studio/` → `src/rust/studio/forge-studio/` (package name `forge-studio` preserved) and updated `src/rust/Cargo.toml` (`[workspace] members` and `[workspace.dependencies] forge-studio = { path = "studio/forge-studio" }`).
- Split `Cargo.toml` features into `default = []`, `server` (gating server-only dependencies: `forge-postgres`, `forge-clients`, `sha2`, `tokio`, `tokio-postgres`, `uuid`), and `test-doubles = []`, with `[[bin]] forge-studio` requiring `["server"]` and `[[test]] bdd_boot` requiring `["server", "test-doubles"]`.
- Gated native/server modules (`artifact/{archive,build,publish,sign,tar}`, `boot/store`, `service/{catalog,dispatch}`, `store/{admission,facade,history,lease,session,strategies}` and `PgStudioStoreClient`) behind `#[cfg(feature = "server")]` while keeping pure domain/wire types, limits, and validation available under default features.

### Step 2 — Move `StudioRelay` into `studio/forge-studio` under `server` feature (`48416be4a`)

- Added `src/rust/studio/forge-studio/src/relay/` (`mod.rs`, `config.rs`, `protocol.rs`, `transport.rs`, `tests/mod.rs`) behind `#[cfg(feature = "server")]`, owning `StudioConfig`, `https_authority`, `RelayConfigError`, `is_destination`, `ProjectGrant`, `StudioRelay`, `StudioRelayFactory`, `LoopbackHttpTransport`, `RelayRejection`, `RelayTransportRequest`, and `RelayTransportResponse`.
- Added `forge-studio = { workspace = true, features = ["server"] }` to `src/rust/portal/forge-ide-web-host/Cargo.toml` and mapped `forge_studio::relay::RelayConfigError` into `HostError` in `src/rust/portal/forge-ide-web-host/src/boot/error.rs`.
- Reduced `src/rust/portal/forge-ide-web-host/src/relays/studio.rs` from the full relay implementation to a thin delegation shim over `forge_studio::relay` preserving the public `StudioConfig` / `is_destination` re-exports and internal `StudioRelay` / `StudioRelayFactory` call sites.

---

## Per-step changes (Steps 3–5)

### Step 3 — Replace handwritten `design/studio.rs` with declarative `forge-ui` `ViewModel` + `forge-ui-web` page (`837ec072a`)

- **New declarative Studio UI in `src/rust/studio/forge-studio/src/ui/`:**
  - `src/rust/studio/forge-studio/Cargo.toml`: added `forge-ui.workspace = true`, `forge-ui-web.workspace = true`, and opt-in feature `build-assets = ["forge-ui-web/build-assets"]`.
  - `src/rust/studio/forge-studio/src/lib.rs`: exported `pub mod ui;`.
  - `src/rust/studio/forge-studio/src/ui/mod.rs` (33 lines): facade exporting the UI contract, model, worker cell, and (`#[cfg(feature = "build-assets")]`) page generator APIs.
  - `src/rust/studio/forge-studio/src/ui/contract.rs` (415 lines): typed Studio domain/wire contract (`ProjectKey`, `StudioProject`, `StudioArtifact`, `StudioBuildEvent`, `StudioBuild`, `SubmitTarget`, `SubmitIntent`, `StudioCheckpoint`, `StudioAction`, `StudioInputAction`, `StudioEvent`, `StudioEffect`, `StudioPresentation`) and the `ViewModel<Action, Effect, Checkpoint>` output frame carrying presentation bindings, prepared effects, and optional Rust-owned checkpoint snapshots.
  - `src/rust/studio/forge-studio/src/ui/model.rs` (696 lines): pure, runtime-free `StudioModel` implementing `forge_ui::RenderView` and `forge_ui::WasmModel` — models session resume, project listing/selection, profile/revision editing, idempotent build submission, status polling with backoff retry, build cancellation, preview artifact opening, checkpoint restoration, stale-reply rejection, and error projection.
  - `src/rust/studio/forge-studio/src/ui/worker.rs` (16 lines): safe `StudioWorkerCell` type alias (`WasmWorkerCell<StudioModel>`) and `worker_cell()` constructor preserving `unsafe_code = "forbid"` while matching the `studio.wasm` worker ABI (`ABI_VERSION = 19`).
  - `src/rust/studio/forge-studio/src/ui/page.rs` (202 lines) & `src/rust/studio/forge-studio/ui/theme.yaml` (18 lines): declarative `forge-ui-web` component tree (`studio_document()`), typed header-routed dispatch and timer bindings (`studio_transport()` covering `ui.session.resume`, `game.project.list`, `game.build.submit`, `game.build.get`, `game.build.cancel`, `game.artifact.get`, plus `schedule_poll` / `schedule_retry_poll` timers), sub-path mount options (`studio_mount()` at `/studio` with `sessionStorage` checkpoint key `forge.studio.workspace`), effect-free registrar (`register_studio_assets`), and deterministic bundle renderers (`build_studio_bundle`, `render_studio_assets`).
  - `src/rust/studio/forge-studio/src/ui/tests.rs` (394 lines): unit tests covering the `StudioModel` state machine, checkpoint restoration, stale-reply handling, worker framing, and declarative asset rendering.
- **Reusable sub-path mounting & bare-reply primitives in `src/rust/ui/forge-ui-web/`:**
  - `src/generate/assets.rs` (303 lines), `src/generate/mod.rs`, `src/lib.rs`, `ui/document.forge`: added validated `MountOptions` (`asset_prefix`, `checkpoint_key`) and `register_mounted_assets` so mounted declarative apps emit prefixed asset paths (`/studio/style.css`, `/studio/main.js`, `/studio/worker.js`) and checkpoint storage attributes.
  - `src/generate/transport.rs`: added `RequestPolicy::bare_reply` for endpoints returning direct typed event payloads without an outer `{protocol_version, event}` wrapper.
  - `src/generate/javascript/{main_dom,main_runtime,worker}.rs`: wired `local_checkpoint` persistence/restoration, `asset_prefix` WASM/worker URLs, and `bare_reply` acceptance in the generated runtime/worker glue.
- **Handwritten controller deleted & Portal host mounted onto declarative assets:**
  - **DELETED** `src/rust/portal/forge-ide-web-host/src/design/studio.rs` (316 lines removed).
  - `src/rust/portal/forge-ide-web-host/src/design/mod.rs` & `src/design/page.rs`: removed `pub mod studio;` and `DesignPage::Studio`.
  - `src/rust/portal/forge-ide-web-host/Cargo.toml`: added `forge-studio = { workspace = true, features = ["build-assets"] }` to `[build-dependencies]`.
  - `src/rust/portal/forge-ide-web-host/build.rs`: added `cargo:rerun-if-changed` watches for `../../studio/forge-studio/src/ui` and `../../studio/forge-studio/ui/theme.yaml`, and generated `studio.html`, `studio.css`, `studio.js`, and `studio-worker.js` from `forge_studio::ui::render_studio_assets()`, keeping the exact `/studio`, `/studio/`, `/studio/style.css`, `/studio/main.js`, and `/studio/worker.js` mount entries in `resources/embedded_assets.yaml`.
  - `src/rust/portal/forge-ide-web-host/tests/consumer.rs`: updated `/studio` page assertions to verify the declarative `<header class="fg-header">` brand link and `/studio/style.css`, `/studio/main.js`, `data-worker="/studio/worker.js"` mount attributes.

### Step 4 — Route `studio/forge-studio` store persistence through `forge-postgres` under `server` (`028477436`)

- **Manifest cleanup (`src/rust/studio/forge-studio/Cargo.toml`):**
  - Removed direct `tokio` dependency and `"dep:tokio"` from the `server` feature; `forge-postgres` now owns the PostgreSQL connection runtime and transaction execution under `server`.
- **Session & strategy routing (`src/rust/studio/forge-studio/src/store/`):**
  - `src/store/strategies/postgres.rs` (144 lines): replaced direct `tokio_postgres::connect` + single-thread Tokio runtime helpers with `parse_pg_config(dsn)` and `session_factory(dsn)` staging a `forge_postgres::boot::DatabaseSessionFactory` over `forge_postgres::PgConfig` for Studio's `forge_studio_api` / `forge_studio_worker` roles against `forge_game` (with `connect_timeout = 4s`, `statement_timeout = 5s`, `owner = "forge-studio"`), plus unit tests for TCP, default-port, Unix-socket, and invalid DSNs.
  - `src/store/session.rs` (123 lines): routed every Studio store operation through `forge_postgres::boot::DatabaseSessionFactory::execute` (`TransactionClient`), `forge_postgres::Tx`, `StatementClient`, and `DatabaseRow`, issuing `SET LOCAL lock_timeout = '4000ms'` inside each transaction and preserving one short-lived transaction per operation.
  - `src/store/facade.rs` (80 lines) & `src/store/client.rs` (147 lines): preserved public `Store::new(dsn)` and `PgStudioStoreClient::new(dsn)` signatures while adding `Store::with_sessions(DatabaseSessionFactory)` and `PgStudioStoreClient::with_sessions(DatabaseSessionFactory)` for explicit `forge-postgres` factory injection (native or scripted).
  - `src/store/admission.rs` (132 lines), `src/store/history.rs` (63 lines), `src/store/lease.rs` (118 lines), `src/store/rows.rs` (55 lines), `src/store/mod.rs` (35 lines), `src/store/strategies/mod.rs`: migrated all `forge_game.builds` and `forge_game.build_events` queries, advisory locks, row decoding, and lease transitions from direct `tokio_postgres::Transaction` / `Row` types to `forge_postgres::Tx` / `DatabaseRow`.
  - `src/store/tests.rs` (146 lines): added offline scripted `SessionProvider` / `SessionClient` tests verifying `status` (`RepeatableRead` + `not_found` preservation), `renew`, and idle `claim` routing through `forge_postgres::Tx`.

### Step 5 — Completion record (`FORGE_WAVE1A_STUDIO_DONE.md`)

- Wrote this completion record at the repository root and committed it on `feature/agy`.

---

## Deletion of `design/studio.rs` and `GEMINI.md` exception status

- **`design/studio.rs` deletion confirmed:** `src/rust/portal/forge-ide-web-host/src/design/studio.rs` was deleted in Step 3 (`837ec072a`) and no longer exists in the tree. `pub mod studio;` and `DesignPage::Studio` are removed from `src/rust/portal/forge-ide-web-host/src/design/{mod,page}.rs`. The Portal host now serves `/studio` and `/studio/{style.css,main.js,worker.js}` exclusively from `forge_studio::ui::render_studio_assets()`.
- **`GEMINI.md` exception ready to retire (not edited in this run):** `GEMINI.md` was intentionally left untouched per scope. Its remaining legacy Studio exception at `GEMINI.md:47-49`:
  > *"Studio's legacy generated JS controller is a documented remaining exception. Do not invent one universal thread layout or claim a proposed Rust Studio controller exists."*
  is now **ready to retire** in the separate documentation sync pass, because Studio's browser application logic now lives in the declarative `forge-ui` `StudioModel` / `ViewModel` and generated `forge-ui-web` assets under `src/rust/studio/forge-studio/src/ui/`.

---

## Step 4 gaps against `forge-postgres` on `main`

Per scope, `src/rust/forge-postgres/` was **not modified** and no new `forge-postgres` APIs were invented. Two concrete surface gaps on `main` were encountered and handled behind the `server` feature:

1. **DSN parsing (`PgConfig` has no `FromStr`), `lock_timeout` / `application_name`, and `ToSql` parameter trait:**
   - `forge_postgres::PgConfig` on `main` accepts structured fields (`host`, `port`, `dbname`, `user`, `password`, `owner`, `connect_timeout`, `statement_timeout`) but does not expose a libpq/URI DSN parser (`FromStr`) or `lock_timeout` / `application_name` fields.
   - `tokio-postgres` therefore remains an optional dependency under the `server` feature in `src/rust/studio/forge-studio/Cargo.toml` solely for:
     - `tokio_postgres::Config::from_str` in `src/rust/studio/forge-studio/src/store/strategies/postgres.rs` to parse Studio DSN strings into `forge_postgres::PgConfig`, and
     - `tokio_postgres::types::ToSql` parameter trait bounds passed into `forge_postgres::Tx` in `src/rust/studio/forge-studio/src/store/session.rs`.
   - `SET LOCAL lock_timeout = '4000ms'` is issued at the start of each `forge_postgres::Tx` in `src/store/session.rs`. No direct `tokio_postgres::connect` calls or direct `tokio` runtime usage remain in `forge-studio`.
2. **No `TransactionMode::ReadOnly` in `forge-postgres`:**
   - `forge_postgres::io_client::TransactionMode` exposes only `Default` and `RepeatableRead` (no `ReadOnly` variant), and `NativeSession::transaction` executes `SELECT set_config('forge.coding_owner', ...)` before invoking the transaction callback, which prevents issuing `SET TRANSACTION READ ONLY` inside the callback.
   - Read-only `status` operations in `src/rust/studio/forge-studio/src/store/session.rs` therefore run under `TransactionMode::RepeatableRead` (preserving snapshot isolation) and execute only `SELECT` statements.

---

## Static checks verified (source-only; no `cargo build` / `test`)

- **Branch ownership:** all commits are on `feature/agy`.
- **`design/studio.rs` absence:** confirmed `src/rust/portal/forge-ide-web-host/src/design/studio.rs` does not exist on disk.
- **Cargo path-dep resolvability:** checked every `path = "..."` across all `src/rust/**/Cargo.toml` manifests — **0 broken paths**.
- **`unsafe_code = "forbid"` preserved:**
  - `src/rust/Cargo.toml` keeps `[workspace.lints.rust] unsafe_code = "forbid"`.
  - `src/rust/studio/forge-studio/Cargo.toml` inherits `[lints] workspace = true`.
  - Grep across all 57 `.rs` files in `src/rust/studio/forge-studio/` confirms **zero** `unsafe` blocks/items/declarations (the only occurrences of the substring `unsafe` are the CSP literal `'wasm-unsafe-eval'` in `src/artifact/limits.rs:10` and `src/bin/forge-studio/config_test.rs:320`).
- **999-line file limit:**
  - All 57 Rust files in `src/rust/studio/forge-studio/` are strictly under 999 lines; largest files: `src/ui/model.rs` (696), `src/artifact/tests/contract.rs` (649), `src/bin/forge-studio.rs` (470), `src/relay/protocol.rs` (469), `src/service/tests/admission.rs` (436), `src/ui/contract.rs` (415), `src/ui/tests.rs` (394), `src/bin/forge-studio/config_test.rs` (344), `src/relay/tests/mod.rs` (288), `src/relay/transport.rs` (279).
  - All modified files in `src/rust/ui/forge-ui-web/` and `src/rust/portal/forge-ide-web-host/src/` are strictly under 999 lines (`main_dom.rs`: 610, `main_runtime.rs`: 507, `page.rs`: 346, `worker.rs`: 336, `assets.rs`: 303).
  - *(Note: pre-existing `src/rust/portal/forge-ide-web-host/tests/consumer.rs` at 3,218 lines received a 12-line assertion update in Step 3 for the `/studio` declarative header/asset links.)*
- **Scope isolation:** `git diff --name-status origin/main..HEAD` confirms zero edits to `AGENT_WORK.md`, `GEMINI.md`, `docs/architecture/`, `dep_policy.yaml`, `src/rust/forge-postgres/`, `src/rust/game/`, `src/rust/games/`, or `src/rust/portal/forge-portal-web/`.
- **Compilation / test execution:** intentionally **not run** in this round per restructure-only rule.

---

## Commit list (`feature/agy`, atop `origin/main` `a6f6d9858`)

1. `1ad6a6ac8` — `refactor(studio): move forge-studio into src/rust/studio/ and split server feature (Wave 1A part 4 step 1)`
2. `48416be4a` — `refactor(studio): move StudioRelay into studio/forge-studio under server feature (Wave 1A part 4 step 2)`
3. `837ec072a` — `feat(studio): replace handwritten design/studio.rs with declarative forge-ui ViewModel and page (Wave 1A part 4 step 3)`
4. `028477436` — `refactor(studio): route studio store persistence through forge-postgres under server feature (Wave 1A part 4 step 4)`
5. *(this commit)* — `docs(wave1a): record Wave 1A part 4 studio migration in FORGE_WAVE1A_STUDIO_DONE.md (Wave 1A part 4 step 5)`
