# Forge Wave 1A Part 2 — Extract `ui/forge-web-host`

- **Branch:** `feature/agy`
- **Base revision (`origin/main`):** `be76d5a95bac5b6767f882ec6c4c9af0e35dac40`
- **Scope:** Wave 1A part 2 ONLY — extract reusable single-user loopback HTTP/1.1 web-host infrastructure (HTTP server core, CSP/CSRF session machinery, rooted-FS static asset serving, and `/forge/v1/dispatch` bridge & protocol) out of `forge-ide-web-host` into `src/rust/ui/forge-web-host`.
- **Out-of-scope / untouched:** `portal/` moves, `studio/` migration (`StudioRelay`, `src/design/studio.rs`), `NativeFiles` and `forge-remote-https` mTLS adapter extraction, `playtest*.rs`, `dep_policy.yaml`, `forge-scene`, `forge-repo-tools`, game crates, and `AGENT_WORK.md`.
- **Build/test policy for this round:** Restructure only — **no `cargo build` or `cargo test` was executed in this round** (per standing instruction). All public paths are preserved through re-export shims in `forge-ide-web-host`.

---

## What moved where (per step)

### Step 1 — Create `src/rust/ui/forge-web-host` and extract loopback HTTP server core (`27844b56d`)

- **Workspace wiring:**
  - `src/rust/Cargo.toml`: added `"ui/forge-web-host"` to `[workspace] members` and `forge-web-host = { path = "ui/forge-web-host" }` to `[workspace.dependencies]`.
  - `src/rust/forge-ide-web-host/Cargo.toml`: added `forge-web-host.workspace = true` and removed direct `httparse` dependency (now owned by `forge-web-host`).
- **New crate (`src/rust/ui/forge-web-host`):**
  - `Cargo.toml`: package `forge-web-host`, inherits `[lints] workspace = true` (`unsafe_code = "forbid"`).
  - `README.md`: crate boundaries and module overview.
  - `src/lib.rs`: crate root exposing `http` and top-level re-exports.
  - `src/http/wire.rs` (503 lines): extracted bounded synchronous HTTP/1.1 request/response wire framing from `forge-ide-web-host/src/http/adapter.rs` (`Request`, `Incoming`, `Response`, `Rejection`, `LimitedBytes`, `read_head`, `complete_request`, `write_response`, `write_response_with_csp`, `browser_admitted`, `remaining`, `status_reason`, `DEFAULT_CSP`, `MAX_HEADER_BYTES`, `RESERVED_PREFIXES`).
  - `src/http/server.rs` (327 lines): extracted single-step accept (`serve_next`) and multi-reader / single-owner loopback worker pool (`serve`, `ServerConfig`, `RouteDecision`, `ServeOutcome`, `ServeError`, `refuse_expired`, `refuse_expired_with_csp`) from `forge-ide-web-host/src/http/pool.rs` and `adapter.rs`.
  - `src/http/mod.rs` (17 lines) and `src/http/tests/{mod,pool}.rs` (3 + 95 lines): module facade and migrated/expanded loopback pool unit tests.
- **Updated callers in `forge-ide-web-host`:**
  - Deleted `src/http/pool.rs` and `src/http/tests/{mod,pool}.rs`.
  - `src/http/mod.rs`: re-exported `forge_web_host::http::ServeOutcome`.
  - `src/http/adapter.rs`: delegates wire framing, `serve_next`, and `serve` to `forge_web_host::http` while keeping Portal route selection and `/forge/v1/dispatch` + `/forge/v1/dispatch/workspace` handlers.
  - `src/service/dispatch.rs`: re-exported `forge_web_host::http::Rejection`.
  - `src/boot/error.rs`: added `impl From<forge_web_host::http::ServeError> for HostError`.
  - `resources/http_tables.yaml`: removed `status_reasons` table (moved into `forge_web_host::http::status_reason`).

### Step 2 — Extract CSP/CSRF session machinery into `forge-web-host` (`c564ee387`)

- **Crate updates (`src/rust/ui/forge-web-host`):**
  - `Cargo.toml`: added `getrandom = "0.4"`, `serde`, and `subtle = "2"` (and removed `subtle` from `forge-ide-web-host/Cargo.toml`).
  - `src/session/state.rs` (461 lines): extracted reusable single-operator CSP/CSRF browser session state machine generic over session payload `B` (`Session<B>`, `SessionAuth`, `SessionConfig`, `SessionError`, `ResumeOutcome`, `random_token`, `constant_time_token_eq`, `validate_csp`, `DEFAULT_COOKIE_NAME`, `DEFAULT_COOKIE_PATH`, `DEFAULT_CSRF_HEADER`, `DEFAULT_MAX_PAIRING_ATTEMPTS`, `DEFAULT_PAIRING_TTL`, `DEFAULT_SESSION_TTL`, `MAX_PAIRING_TTL`, `MAX_SESSION_TTL`, `TOKEN_HEX_LEN`).
  - `src/session/origin.rs` (50 lines): extracted canonical HTTPS origin validation (`https_authority`) from `forge-ide-web-host/src/boot/config.rs`.
  - `src/session/mod.rs` (16 lines) and `src/session/tests/{mod,state}.rs` (3 + 321 lines): module facade and unit tests covering pairing, TTL expiry, constant-time CSRF/cookie checks, trusted-proxy resume & epoch rotation, CSP validation, and HTTPS origin parsing.
  - `src/lib.rs` & `README.md`: exposed `pub mod session;` and top-level session re-exports.
- **Updated callers in `forge-ide-web-host`:**
  - `src/boot/config.rs`: replaced inline `SessionAuth` definition with `pub use forge_web_host::session::SessionAuth;` and delegated `https_authority` to `forge_web_host::session::https_authority`.
  - `src/boot/error.rs`: added `impl From<forge_web_host::session::SessionError> for HostError`.
  - `src/session/mod.rs`: re-exported `pub(crate) use forge_web_host::session::random_token;`.
  - `src/session/state.rs`: thinned to a 114-line Portal adapter `Session(CoreSession<PortalSessionBody>)` wrapping Portal `Catalog` and `Workspaces`.
  - `src/http/adapter.rs` & `src/service/host.rs`: switched cookie/CSRF header constants and session accessors to `forge_web_host::session`.

### Step 3 — Extract rooted-FS static asset serving into `forge-web-host` (`a6299a9a6`)

- **Crate updates (`src/rust/ui/forge-web-host`):**
  - `Cargo.toml`: enabled `fs` feature on `forge-clients` (and `test-doubles` in `[dev-dependencies]`), added `forge-core.workspace = true`, `serde_json = "1"`, and `sha2 = "0.10"`.
  - `src/assets.rs` (716 lines): extracted manifest-verified static asset loading and HTTP/1.1 serving (`Assets`, `AssetFactory`, `AssetReader`, `RootedFsReader`, `BundleSpec`, `AssetError`, `matches_digest`, `UI_ASSET_NAMES`, `UI_FORMAT_VERSION`, `UI_ABI_VERSION`, `MAX_MANIFEST_BYTES`, `MAX_UI_ASSET_BYTES`) expressed over `forge-clients::fs` (`FsOps` + `FsConfig::with_root` via `RootedFsReader`) with the pluggable `AssetReader` seam and `serve_request_with` fallback hook; includes unit tests driven by `forge-clients` `test-doubles`.
  - `src/lib.rs` & `README.md`: exposed `pub mod assets;` and top-level asset re-exports.
- **Updated callers in `forge-ide-web-host`:**
  - Added `src/assets/native.rs` (33 lines): `NativeAssetReader(NativeFiles)` implementing `forge_web_host::assets::AssetReader` so `forge-ide-web-host` preserves `forge_ide::filesystem::NativeFiles` (`cap-std` no-follow directory capability) while plugging into `CoreAssets::load`.
  - `src/assets/bundle.rs` (275 lines): wraps `forge_web_host::assets::Assets` (`CoreAssets`) for the 5-file generated UI bundle and layers Portal's optional cooked game bundle, replay-archive reader, and compile-time embedded character assets on top via `extend_files` and `serve_request_with`.
  - `src/assets/mod.rs`: wired `mod native;`, keeping `pub(crate) use bundle::{AssetFactory, Assets};`.
  - `src/boot/error.rs`: added `impl From<forge_web_host::assets::AssetError> for HostError`.
  - `src/http/adapter.rs`: delegated static asset serving to `assets.serve_request(&r)`.
  - `resources/http_tables.yaml`: removed `RESERVED_PREFIXES` (moved to `forge_web_host::http::RESERVED_PREFIXES`).

### Step 4 — Extract `/forge/v1/dispatch` bridge and protocol into `forge-web-host` (`76499559b`)

- **Crate updates (`src/rust/ui/forge-web-host`):**
  - `src/dispatch/protocol.rs` (318 lines): extracted `/forge/v1/dispatch` header parsing, trust-boundary context, canonical reply envelope, and session admission helpers (`DispatchConfig`, `DispatchHead`, `DispatchContext`, `DispatchReply<E>`, `parse_dispatch_head`, `admit_session_destination`, `admit_with`, `DISPATCH_PATH`, `ENVELOPE_VERSION`, `CONTRACT_VERSION`, `CONTRACT_VERSION_HEADER`, `SESSION_OPEN_DESTINATION`, `SESSION_RESUME_DESTINATION`, `ALLOWED_FORGE_HEADERS`, `TARGET_ONLY_HEADERS`).
  - `src/dispatch/bridge.rs` (230 lines): extracted single-owner typed dispatch bridge (`Bridge<P, E>`, `BridgeBuilder<P, E>`, `DispatchBuildError`, `map_dispatch_error`) backed by `forge_core::bridge::Bridge`.
  - `src/dispatch/mod.rs` (20 lines) and `src/dispatch/tests/{mod,bridge}.rs` (3 + 392 lines): module facade and unit tests covering header validation, unknown/duplicate/target-only headers, session and authenticated destination admission, `BridgeBuilder` registration/dispatch, error mapping, and `DispatchReply::into_response` size enforcement.
  - `src/lib.rs` & `README.md`: exposed `pub mod dispatch;` and top-level dispatch re-exports.
- **Updated callers in `forge-ide-web-host`:**
  - `src/service/dispatch.rs` (56 lines): narrowed to Portal's `Command`/`Kind` sum, `Reply = DispatchReply<UiEvent>`, `AppBridge = Bridge<Command, UiEvent>`, and Portal's `admit` predicate delegating to `forge_web_host::dispatch::admit_with`, plus crate-internal re-exports of the moved bridge types.
  - `src/service/host.rs` (243 lines): switched `Host` assembly and dispatch to `BridgeBuilder`/`AppBridge` from `forge_web_host::dispatch`.
  - `src/http/adapter.rs` (216 lines): replaced inline dispatch-header parsing and envelope serialization with `parse_dispatch_head`, `DispatchConfig`, and `DispatchReply::into_response`.
  - `src/boot/error.rs`: added `impl From<forge_web_host::dispatch::DispatchBuildError> for HostError`.
  - `resources/http_tables.yaml`: removed `ALLOWED_FORGE_HEADERS` and `TARGET_ONLY_HEADERS` (now in `forge_web_host::dispatch`), leaving only Portal's `AGENTS_REDIRECT_PATHS`.

### Step 5 — Completion record (`FORGE_WAVE1A_WEBHOST_DONE.md`)

- Wrote this completion record at the repository root and committed it on `feature/agy`.

---

## What stayed in `forge-ide-web-host` and why

- **`NativeFiles` adapter (`src/assets/native.rs`) — Portal job:** Bridges `forge_ide::filesystem::NativeFiles` (`cap-std` directory-capability I/O) to `forge_web_host::assets::AssetReader`. Kept out of `forge-web-host` so `forge-web-host` has zero dependency on `forge-ide`.
- **`forge-remote-https` / mTLS client adapters and node configuration (`src/boot/{config,registration,memory,compatibility/*}.rs`, `src/service/{inspection,edit_write}.rs`) — Portal job:** Depends on `forge-remote`, `forge-remote-https`, `forge-ide`, and `rustls`/mTLS credentials, which belong to the Portal host rather than the `ui/` boundary.
- **`StudioRelay` (`src/relays/studio.rs`) and `src/design/studio.rs` — Studio migration job:** Studio preview relay and Studio design page are explicitly scoped to the later `studio/` migration job.
- **Portal relays (`src/relays/{chat,presence,usage,work}.rs`) and Portal workspace leases (`src/session/workspace.rs`) — Portal job:** Portal-specific async/HTTP relays (`hyper`/`tokio`), Agents/Work/Usage/Chat-workspace dispatch, and in-memory tab workspace persistence stay with the Portal host.
- **Portal dispatch handlers, state, and host assembly (`src/service/{dispatch,state,host,factory,projection}.rs`) — Portal job:** Portal `Command`/`Kind` variants (`ide.inspect`, `ide.source`, `ide.edit_write`), `UiEvent`/`Catalog` projections, and `Host`/`HostFactory` composition depend on `forge-ide-ui` and `forge-ide`.
- **Cooked game assets, replay archives, embedded character assets, and design/playtest pages (`src/assets/{bundle,character}.rs`, `src/design/*.rs`, `resources/{character_assets,embedded_assets*}.yaml`, `design/`) — Portal / Playtest jobs:** Game/playtest manifests, character sprites, and Portal documentation routes remain outside `forge-web-host` (which serves generic manifest-verified UI bundles only).
- **Portal binary, build script, fixtures, and integration/BDD suites (`src/bin/forge-ide-web-host.rs`, `build.rs`, `examples/loopback_fixture.rs`, `tests/`) — Portal job:** Portal entrypoint and end-to-end host tests remain untouched.

---

## Re-export shims and adapters added in `forge-ide-web-host`

### Public API preserved (unchanged caller paths)

1. **`src/rust/forge-ide-web-host/src/http/mod.rs`** (re-exported from `src/lib.rs` as `forge_ide_web_host::ServeOutcome`):
   - `pub use forge_web_host::http::ServeOutcome;`
2. **`src/rust/forge-ide-web-host/src/boot/config.rs`** (re-exported from `src/boot/mod.rs` and `src/lib.rs` as `forge_ide_web_host::SessionAuth` and `forge_ide_web_host::boot::SessionAuth`):
   - `pub use forge_web_host::session::SessionAuth;`
   - `pub(crate) fn https_authority(origin: &str) -> Result<&str, HostError>` delegates to `forge_web_host::session::https_authority(origin).map_err(HostError::from)`.
3. **`src/rust/forge-ide-web-host/src/boot/error.rs`**:
   - Preserves `HostError` public enum and adds lossless conversions:
     - `impl From<forge_web_host::http::ServeError> for HostError`
     - `impl From<forge_web_host::session::SessionError> for HostError`
     - `impl From<forge_web_host::assets::AssetError> for HostError`
     - `impl From<forge_web_host::dispatch::DispatchBuildError> for HostError`

### Crate-internal shims and adapters

4. **`src/rust/forge-ide-web-host/src/http/adapter.rs`**:
   - Delegates `serve` and `serve_next` to `forge_web_host::http::{serve, serve_next}` with Portal's `RouteDecision` classifier, `asset_response`, and `serve_incoming`, and delegates `/forge/v1/dispatch` parsing/response building to `forge_web_host::dispatch::{parse_dispatch_head, DispatchConfig, DispatchHead, DISPATCH_PATH}`.
5. **`src/rust/forge-ide-web-host/src/session/mod.rs`**:
   - `pub(crate) use forge_web_host::session::random_token;`
6. **`src/rust/forge-ide-web-host/src/session/state.rs`**:
   - `pub(crate) struct Session(forge_web_host::session::Session<PortalSessionBody>);` — thin delegation wrapper preserving Portal's exact `Session` methods (`new`, `pairing_code`, `pair`, `authenticated`, `resume_proxy`, `csrf_matches`, `catalog`, `csrf`, `cookie_header`, `epoch`, `workspaces_mut`).
7. **`src/rust/forge-ide-web-host/src/assets/native.rs`**:
   - `pub(super) struct NativeAssetReader(NativeFiles);` implementing `forge_web_host::assets::AssetReader`.
8. **`src/rust/forge-ide-web-host/src/assets/bundle.rs`**:
   - `pub(super) const NAMES: [(&str, &str); 5] = forge_web_host::assets::UI_ASSET_NAMES;`
   - `Assets` wraps `forge_web_host::assets::Assets` (`CoreAssets`) and delegates UI bundle loading/serving (`CoreAssets::load(&reader)`, `inner.serve_request_with(...)`, `matches_digest`) while retaining Portal's cooked game, replay archive, and embedded character asset paths.
9. **`src/rust/forge-ide-web-host/src/service/dispatch.rs`**:
   - `pub(crate) use forge_web_host::dispatch::{admit_with, Bridge, BridgeBuilder, DispatchContext as Context, DispatchReply, SESSION_OPEN_DESTINATION, SESSION_RESUME_DESTINATION};`
   - `pub(crate) use forge_web_host::http::Rejection;`
   - `pub(crate) type Reply = DispatchReply<UiEvent>;`
   - `pub(super) type AppBridge = Bridge<Command, UiEvent>;`
   - `pub(super) fn admit(header: &Header, c: &Context) -> Result<(), AdmissionDenied>` delegates to `forge_web_host::dispatch::admit_with`.

---

## Static checks verified (source-only; no `cargo build`/`test`)

- **Branch ownership:** all commits are on `feature/agy`.
- **`forge-web-host` dependency boundary (`src/rust/ui/forge-web-host/Cargo.toml`):**
  - `[dependencies]`: `forge-clients` (`cloudflare-access`, `fs`), `forge-core`, `getrandom`, `httparse`, `serde`, `serde_json`, `sha2`, `subtle`.
  - `[dev-dependencies]`: `forge-clients` (`cloudflare-access`, `fs`, `test-doubles`).
  - **Zero** dependencies or code imports on `forge-ide`, `forge-remote*`, `forge-game-*`, `forge-studio`, `forge-postgres`, `syn`, or `rustls` (grep across `src/rust/ui/forge-web-host/` returns only one doc-comment mention of `forge-ide`'s `NativeFiles` in `src/assets.rs:7`).
- **Workspace `unsafe_code = "forbid"`:** `src/rust/ui/forge-web-host/Cargo.toml` inherits `[lints] workspace = true`; grep confirms zero `unsafe` blocks/attributes in `src/rust/ui/forge-web-host/` (the only occurrences of the substring `unsafe` are the README note on `unsafe_code = "forbid"` and `'wasm-unsafe-eval'` in the CSP header string).
- **999-line file limit:** every created and modified Rust file is strictly under 999 lines:
  - Largest in `src/rust/ui/forge-web-host/`: `src/assets.rs` (716 lines), `src/http/wire.rs` (503 lines), `src/session/state.rs` (461 lines), `src/dispatch/tests/bridge.rs` (392 lines), `src/http/server.rs` (327 lines), `src/session/tests/state.rs` (321 lines), `src/dispatch/protocol.rs` (318 lines), `src/dispatch/bridge.rs` (230 lines).
  - Largest modified in `src/rust/forge-ide-web-host/`: `src/boot/config.rs` (421 lines), `src/assets/bundle.rs` (275 lines), `src/service/host.rs` (243 lines), `src/http/adapter.rs` (216 lines).
- **Scope isolation:** `git diff --name-status origin/main..HEAD` confirms no edits to `AGENT_WORK.md`, `dep_policy.yaml`, `forge-scene`, `forge-repo-tools`, any game crate, `src/relays/studio.rs`, `src/design/studio.rs`, or `playtest*.rs`.
- **Compilation / test execution:** intentionally **not run** in this round per standing restructure-only rule; compilation and test verification belong to the subsequent verification wave.

---

## Commit list (`feature/agy`, atop `origin/main` `be76d5a95`)

1. `27844b56d` — `feat(forge-web-host): extract loopback HTTP server core into ui/forge-web-host (Wave 1A part 2 step 1)`
2. `c564ee387` — `feat(forge-web-host): extract CSP/CSRF session machinery into ui/forge-web-host (Wave 1A part 2 step 2)`
3. `a6299a9a6` — `feat(forge-web-host): extract rooted-FS static asset serving into ui/forge-web-host (Wave 1A part 2 step 3)`
4. `76499559b` — `feat(forge-web-host): extract /forge/v1/dispatch bridge and protocol into ui/forge-web-host (Wave 1A part 2 step 4)`
5. *(this commit)* — `docs(wave1a): record Wave 1A part 2 forge-web-host extraction in FORGE_WAVE1A_WEBHOST_DONE.md (Wave 1A part 2 step 5)`
