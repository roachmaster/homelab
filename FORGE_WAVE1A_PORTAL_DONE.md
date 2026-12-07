# Forge Wave 1A Part 3 — Portal Compartment (`src/rust/portal/`) Rebase

- **Branch:** `feature/agy`
- **Base revision (`origin/main`):** `62565396b06235647af096dc12e301d671de9bf6`
- **Scope:** Wave 1A part 3 ONLY — relocate the Portal IDE crates (`forge-remote`, `forge-remote-https`, `forge-ide`, `forge-ide-web-host`) into `src/rust/portal/` and extract the Portal web application crate `src/rust/portal/forge-portal-web` on top of the merged `ui/` compartment (`ui/forge-ui`, `ui/forge-ui-web`, `ui/forge-web-host`).
- **Out-of-scope / untouched:** `StudioRelay` extraction (`src/relays/studio.rs`) and `src/design/studio.rs` (moved untouched inside `portal/forge-ide-web-host` for the next `studio/` migration job), `forge-studio`, `playtest*.rs` (left untouched in `forge-ide-web/src/playtest/` and moved untouched inside `portal/forge-ide-web-host/src/design/`), `dep_policy.yaml`, `game/`, `games/`, and `AGENT_WORK.md`.
- **Build/test policy for this round:** Restructure only — **no `cargo build` or `cargo test` was executed in this round** (per standing instruction). All relocated package names and public Rust paths are preserved.

---

## Per-step moves

### Step 1 — Move `forge-remote` and `forge-remote-https` into `src/rust/portal/` (`ecca2cf50`)

- **Directory moves (`git mv`):**
  - `src/rust/forge-remote/` → `src/rust/portal/forge-remote/` (package name `forge-remote` preserved; zero internal source changes).
  - `src/rust/forge-remote-https/` → `src/rust/portal/forge-remote-https/` (package name `forge-remote-https` preserved; zero internal Rust source changes).
- **Workspace & path updates:**
  - `src/rust/Cargo.toml`: replaced `"forge-remote", "forge-remote-https"` with `"portal/forge-remote", "portal/forge-remote-https"` in `[workspace] members`.
  - Updated path dependencies in `forge-agent/Cargo.toml`, `forge-ide-web-host/Cargo.toml`, `forge-ide/Cargo.toml`, `forge-ide/tests/consumer/Cargo.toml`, `portal/forge-remote-https/Cargo.toml`, and `portal/forge-remote-https/tests/consumer/Cargo.toml`.
  - Updated `src/rust/.gitignore` (`!portal/forge-remote/src/target/` and `!portal/forge-remote/src/target/**`) so `forge-remote`'s `src/target` source module remains unignored.
  - Updated consumer cache path `"src/rust/portal/forge-remote-https/target"` in `src/rust/forge-work-worker/src/consumer_cache.rs` and `src/rust/forge-work-worker/src/consumer_cache_test.rs`.

### Step 2 — Move `forge-ide` into `src/rust/portal/` (`3d720b4e9`)

- **Directory move (`git mv`):**
  - `src/rust/forge-ide/` → `src/rust/portal/forge-ide/` (package name `forge-ide` preserved).
- **Workspace & path updates:**
  - `src/rust/Cargo.toml`: replaced `"forge-ide"` with `"portal/forge-ide"` in `[workspace] members`.
  - Updated path dependencies in `forge-agent/Cargo.toml` (both `[dependencies]` and `[target.'cfg(unix)'.dependencies]`), `forge-ide-web-host/Cargo.toml`, `portal/forge-ide/Cargo.toml`, `portal/forge-ide/tests/consumer/Cargo.toml`, `portal/forge-remote-https/Cargo.toml`, and `portal/forge-remote-https/tests/consumer/Cargo.toml`.
  - Updated `forge_macros::render_template!` resource path in `src/rust/portal/forge-ide/src/task/cli/bridge.rs` (`"forge-ide/resources/cli_commands.yaml"` → `"portal/forge-ide/resources/cli_commands.yaml"`).
  - Updated consumer cache path `"src/rust/portal/forge-ide/target"` in `src/rust/forge-work-worker/src/consumer_cache.rs` and `src/rust/forge-work-worker/src/consumer_cache_test.rs`.

### Step 3 — Extract `src/rust/portal/forge-portal-web` from `forge-ide-web` (`cbd4f262a`)

- **Workspace wiring:**
  - `src/rust/Cargo.toml`: added `"portal/forge-portal-web"` to `[workspace] members` and `forge-portal-web = { path = "portal/forge-portal-web" }` to `[workspace.dependencies]`.
- **New crate (`src/rust/portal/forge-portal-web`):**
  - `Cargo.toml` (30 lines) & `README.md` (29 lines): package `forge-portal-web`, `crate-type = ["rlib", "cdylib"]`, built directly on `forge-ui-web` and `forge-ide-ui` with opt-in `build-assets` feature.
  - `src/lib.rs` (19 lines): crate root exposing `WasmWorkerCell`, `export_wasm_worker`, `__forge_ui_web` (doc-hidden under `build-assets`), `wasm` (under `wasm32`), and `generate` (under `build-assets`).
  - `src/wasm.rs` (23 lines): canonical Portal IDE `/app.wasm` worker entrypoint (`forge_ui_web::export_wasm_worker!(forge_ide_ui::UiModel)`).
  - `src/generate/mod.rs` (96 lines): `PortalDocument` route-type alias, Portal `component!` route macro shims (`Home`, `Design`, `AutonomousAgents`) delegating to `forge_ui_web::component!`, and re-exports of `forge_ui_web::generate` symbols plus Portal's `application` module.
  - `src/generate/application/` (moved from `forge-ide-web/src/generate/application/`):
    - `mod.rs` (18 lines): Portal route constants (`PORTAL_ROUTE_HOME`, `PORTAL_ROUTE_DESIGN`, `PORTAL_ROUTE_AUTONOMOUS_AGENTS`) and facade exports.
    - `document.rs` (405 lines): `ide_document()` with `PortalDocument`, `open-document` editor trigger, `document-text` active editor, and `leave-confirmation` dialog.
    - `transport.rs` (269 lines): `ide_transport()` with `/forge/v1/dispatch/workspace` checkpointing and `ide.*` / `ui.session.*` bindings.
    - `cicd.rs` (52 lines), `delivery.rs` (29 lines), `external_agents.rs` (14 lines), `theme.rs` (2 lines), and `ui/theme.yaml` (moved from `forge-ide-web/ui/theme.yaml`).
  - `src/generate/tests/{mod,html}.rs` (3 + 42 lines): Portal HTML generation unit tests moved from `forge-ide-web`.
  - `src/bin/forge-portal-assets.rs` (68 lines): Portal asset-bundle generator binary (`required-features = ["build-assets"]`).
  - `tests/portal_assets.rs` (100 lines) & `tests/binary.rs` (54 lines): Portal asset generation and binary CLI integration tests.
- **Updated `src/rust/forge-ide-web` (compatibility facade + untouched playtest):**
  - `Cargo.toml`: added optional `forge-portal-web.workspace = true` enabled under `build-assets` (`"dep:forge-portal-web"`, `"forge-portal-web/build-assets"`).
  - `src/lib.rs` (22 lines), `src/generate/mod.rs` (12 lines), and `src/wasm.rs` (10 lines): narrowed to thin re-export shims delegating Portal generation to `forge_portal_web::generate` / `forge_portal_web::component` while retaining `mod playtest;` untouched.

### Step 4 — Move `forge-ide-web-host` into `src/rust/portal/` (`41771a2fb`)

- **Crate naming & relocation choice:**
  - Relocated the entire Portal host crate intact via `git mv` (`src/rust/forge-ide-web-host/` → `src/rust/portal/forge-ide-web-host/`) and **kept the package name `forge-ide-web-host`** (it is the same crate relocating, rather than a new split crate).
  - Kept `NativeFiles` adapter (`src/assets/native.rs`), `forge-remote-https` mTLS wiring, Portal dispatch handlers & relays, and—per scope—moved `StudioRelay` (`src/relays/studio.rs`) and `src/design/studio.rs` (plus `src/design/playtest*.rs`) with it completely untouched (`R100` pure renames).
- **Workspace, path-dep, and relative/repo path updates:**
  - `src/rust/Cargo.toml`: replaced `"forge-ide-web-host"` with `"portal/forge-ide-web-host"` in `[workspace] members`.
  - Updated path dependencies in `src/rust/forge-agent/Cargo.toml` and `src/rust/portal/forge-ide-web-host/Cargo.toml`.
  - Updated compile-time `render_template!`, `include_str!`, `cargo:rerun-if-changed`, and embedded asset source relative paths inside `src/rust/portal/forge-ide-web-host/`.
  - Updated repo-relative paths pointing at `src/rust/portal/forge-ide-web-host/` in `forge-asset-cook`, `forge-doc-tools`, and `forge-repo-tools/resources/process_exec_policy.yaml`.

### Step 5 — Completion record (`FORGE_WAVE1A_PORTAL_DONE.md`)

- Wrote this completion record at the repository root and committed it on `feature/agy`.

---

## `forge-ide-web` remainder decision

**Decision:** Keep `src/rust/forge-ide-web` in the workspace as a minimal compatibility facade and playtest WASM home; do **not** remove it in Wave 1A part 3.

### What moved into `src/rust/portal/forge-portal-web`

- Portal IDE `/app.wasm` worker entrypoint (`src/wasm.rs`).
- All Portal declarative UI modules (`src/generate/application/{mod,document,transport,cicd,delivery,external_agents,theme}.rs`) and `ui/theme.yaml`.
- `PortalDocument` type alias, Portal route constants (`PORTAL_ROUTE_HOME`, `PORTAL_ROUTE_DESIGN`, `PORTAL_ROUTE_AUTONOMOUS_AGENTS`), Portal `component!` route macro arms, `open-document` / `document-text` / `leave-confirmation` hooks, and `/forge/v1/dispatch/workspace` checkpoint bindings.
- Portal HTML generation unit tests (`src/generate/tests/`) and the standalone `forge-portal-assets` generator binary (`src/bin/forge-portal-assets.rs`) with its integration tests (`tests/portal_assets.rs`, `tests/binary.rs`).

### What stayed in `src/rust/forge-ide-web` and why

1. **Untouched playtest WASM module (`src/playtest/{mod,abi,asset,collision,level,replay,wire}.rs`) and `[target.'cfg(target_arch = "wasm32")'.dependencies]` (`forge-game-runtime`, `sha2`):** Explicitly out of scope for Wave 1A part 3; leaving `playtest` untouched in `forge-ide-web` keeps `forge-portal-web` completely free of `forge-game-runtime` and `sha2`.
2. **Compatibility shims (`src/lib.rs`, `src/generate/mod.rs`, `src/wasm.rs`, `src/bin/forge-ui-assets.rs`):** Thin re-exports of `forge_portal_web::generate`, `forge_portal_web::component`, `forge_ui_web::{export_wasm_worker, WasmWorkerCell}`, and the one-line `export_wasm_worker!(forge_ide_ui::UiModel)` shim keep existing `forge_ide_web.wasm` harnesses (`wasm_abi.mjs`, `playtest-wire.mjs`, `forge-ui-assets`, and `forge-repo ui build`) unbroken until the subsequent playtest extraction switches them to `forge-portal-web` and `forge-playtest-web`.
3. **Browser QA and wire test suites (`tests/browser/*`, `tests/generation.rs`, `tests/binary.rs`, `tests/input-presentation.mjs`, `tests/playtest-wire.mjs`, `README.md`, `WORKBENCH.md`):** Preserved in place without churn so existing browser QA entrypoints remain intact.

---

## `forge-portal-web` dependency check (no `forge-game-runtime` or `sha2`)

Full `[features]` and `[dependencies]` sections of `src/rust/portal/forge-portal-web/Cargo.toml`:

```toml
[features]
default = []
build-assets = [
    "forge-ui-web/build-assets",
    "dep:forge-core",
]

[dependencies]
forge-ide-ui = { path = "../../forge-ide-ui" }
forge-ui-web.workspace = true
forge-core = { workspace = true, optional = true }
```

- **Default / `wasm32` profile dependencies:** ONLY `forge-ide-ui` and `forge-ui-web`. There is **no** `[target.'cfg(target_arch = "wasm32")'.dependencies]` table, **no** `forge-game-runtime`, and **no** `sha2`.
- **`build-assets` (native opt-in) feature:** enables only `forge-ui-web/build-assets` and optional `forge-core` (still no direct `forge-game-runtime` or `sha2`).
- **Source grep check across `src/rust/portal/forge-portal-web/`:** zero code or manifest dependencies on `forge-game-runtime` or `sha2` (only explanatory doc comments in `README.md` and `tests/portal_assets.rs`).

---

## Every path dependency and path reference updated

### 1. Workspace manifest (`src/rust/Cargo.toml`)

- `[workspace] members`:
  - `"forge-remote"` → `"portal/forge-remote"` (Step 1)
  - `"forge-remote-https"` → `"portal/forge-remote-https"` (Step 1)
  - `"forge-ide"` → `"portal/forge-ide"` (Step 2)
  - Added `"portal/forge-portal-web"` (Step 3)
  - `"forge-ide-web-host"` → `"portal/forge-ide-web-host"` (Step 4)
- `[workspace.dependencies]`:
  - Added `forge-portal-web = { path = "portal/forge-portal-web" }` (Step 3)

### 2. Crate `Cargo.toml` path dependencies

| Manifest | Dependency | Before (`origin/main`) | Final (`HEAD`) | Step(s) |
|---|---|---|---|---|
| `src/rust/forge-agent/Cargo.toml` | `forge-remote` | `../forge-remote` | `../portal/forge-remote` | 1 |
| `src/rust/forge-agent/Cargo.toml` | `forge-remote-https` | `../forge-remote-https` | `../portal/forge-remote-https` | 1 |
| `src/rust/forge-agent/Cargo.toml` | `forge-ide` (`[dependencies]`) | `../forge-ide` | `../portal/forge-ide` | 2 |
| `src/rust/forge-agent/Cargo.toml` | `forge-ide` (`[target.'cfg(unix)'.dependencies]`) | `../forge-ide` | `../portal/forge-ide` | 2 |
| `src/rust/forge-agent/Cargo.toml` | `forge-ide-web-host` (`[dev-dependencies]`) | `../forge-ide-web-host` | `../portal/forge-ide-web-host` | 4 |
| `src/rust/portal/forge-remote-https/Cargo.toml` | `forge-ide` | `../forge-ide` | `../forge-ide` (via `../../forge-ide` in Step 1 → `../forge-ide` in Step 2) | 1, 2 |
| `src/rust/portal/forge-remote-https/Cargo.toml` | `forge-remote` | `../forge-remote` | `../forge-remote` (peer in `portal/`) | 1 |
| `src/rust/portal/forge-remote-https/Cargo.toml` | `forge-clients` (`[dev-dependencies]`) | `../forge-clients` | `../../forge-clients` | 1 |
| `src/rust/portal/forge-remote-https/tests/consumer/Cargo.toml` | `forge-core` | `../../../forge-core` | `../../../../forge-core` | 1 |
| `src/rust/portal/forge-remote-https/tests/consumer/Cargo.toml` | `forge-ide` | `../../../forge-ide` | `../../../forge-ide` (via `../../../../forge-ide` in Step 1 → `../../../forge-ide` in Step 2) | 1, 2 |
| `src/rust/portal/forge-ide/Cargo.toml` | `forge-remote` | `../forge-remote` | `../forge-remote` (via `../portal/forge-remote` in Step 1 → `../forge-remote` in Step 2) | 1, 2 |
| `src/rust/portal/forge-ide/tests/consumer/Cargo.toml` | `forge-core` | `../../../forge-core` | `../../../../forge-core` | 2 |
| `src/rust/portal/forge-ide/tests/consumer/Cargo.toml` | `forge-remote` | `../../../forge-remote` | `../../../forge-remote` (via `../../../portal/forge-remote` in Step 1 → `../../../forge-remote` in Step 2) | 1, 2 |
| `src/rust/portal/forge-portal-web/Cargo.toml` | `forge-ide-ui` | *(new crate)* | `../../forge-ide-ui` | 3 |
| `src/rust/portal/forge-portal-web/Cargo.toml` | `forge-ui-web`, `forge-core` | *(new crate)* | `workspace = true` | 3 |
| `src/rust/forge-ide-web/Cargo.toml` | `forge-portal-web` | *(added optional)* | `workspace = true` | 3 |
| `src/rust/portal/forge-ide-web-host/Cargo.toml` | `forge-remote` | `../forge-remote` | `../forge-remote` (via `../portal/forge-remote` in Step 1 → `../forge-remote` in Step 4) | 1, 4 |
| `src/rust/portal/forge-ide-web-host/Cargo.toml` | `forge-remote-https` | `../forge-remote-https` | `../forge-remote-https` (via `../portal/forge-remote-https` in Step 1 → `../forge-remote-https` in Step 4) | 1, 4 |
| `src/rust/portal/forge-ide-web-host/Cargo.toml` | `forge-ide` | `../forge-ide` | `../forge-ide` (via `../portal/forge-ide` in Step 2 → `../forge-ide` in Step 4) | 2, 4 |
| `src/rust/portal/forge-ide-web-host/Cargo.toml` | `forge-ide-ui` (`[dependencies]` & `[build-dependencies]`) | `../forge-ide-ui` | `../../forge-ide-ui` | 4 |
| `src/rust/portal/forge-ide-web-host/Cargo.toml` | `forge-scene` (`[dev-dependencies]`) | `../forge-scene` | `../../forge-scene` | 4 |

### 3. Non-Cargo path references updated for relocated directories

- **Step 1:**
  - `src/rust/.gitignore`: `!portal/forge-remote/src/target/` and `!portal/forge-remote/src/target/**`.
  - `src/rust/forge-work-worker/src/consumer_cache.rs` & `consumer_cache_test.rs`: `"src/rust/portal/forge-remote-https/target"`.
- **Step 2:**
  - `src/rust/portal/forge-ide/src/task/cli/bridge.rs`: `render_template!` input `"portal/forge-ide/resources/cli_commands.yaml"`.
  - `src/rust/forge-work-worker/src/consumer_cache.rs` & `consumer_cache_test.rs`: `"src/rust/portal/forge-ide/target"`.
- **Step 4:**
  - `src/rust/forge-asset-cook/src/bin/forge-asset-cook.rs`: default output dir `"src/rust/portal/forge-ide-web-host/design/characters"`.
  - `src/rust/forge-doc-tools/src/captures.rs` & `tests/bdd.rs`: `"src/rust/portal/forge-ide-web-host/design"`.
  - `src/rust/forge-repo-tools/resources/process_exec_policy.yaml`: `portal/forge-ide-web-host/examples/loopback_fixture.rs`.
  - `src/rust/portal/forge-ide-web-host/build.rs`: `../../../../docs/design/implementation-status.md` and `../../../../docs/architecture/content-identity.md`.
  - `src/rust/portal/forge-ide-web-host/resources/embedded_assets.yaml`: 20 diagram SVG relative paths adjusted from `../../../../../docs/...` to `../../../../../../docs/...`.
  - `src/rust/portal/forge-ide-web-host/src/assets/bundle.rs`, `src/assets/character.rs`, `src/http/adapter.rs`: `forge_macros::render_template!` paths prefixed with `portal/`.
  - `src/rust/portal/forge-ide-web-host/src/design/{content_identity,game_engine,implementation}.rs`: `include_str!` / `SOURCE_PATH` adjusted one level deeper for `portal/`.
  - `src/rust/portal/forge-ide-web-host/tests/{bdd_boot,document_markup}.rs` and `tests/consumer/{connector,ide_scenarios}.rs`, `tests/consumer/work/{bridge_edge,ci_receipts}.rs`: `include_str!` fixture/feature/doc paths adjusted one level deeper for `portal/`.

---

## Static checks verified (source-only; no `cargo build`/`test`)

- **Branch ownership:** all commits are on `feature/agy`.
- **Cargo path-dep resolvability:** checked every `path = "..."` across all `src/rust/**/Cargo.toml` manifests — **0 broken paths**.
- **`unsafe_code` policy preserved:**
  - `src/rust/Cargo.toml` keeps `[workspace.lints.rust] unsafe_code = "forbid"`.
  - `portal/forge-remote`, `portal/forge-remote-https`, `portal/forge-ide`, and `portal/forge-ide-web-host` all inherit `[lints] workspace = true`.
  - `portal/forge-portal-web` preserves `forge-ide-web`'s documented `[lints.rust] unsafe_code = "deny"` (for raw WASM exports generated by `forge_ui_web::export_wasm_worker!`); grep confirms zero `unsafe` blocks/items in `src/rust/portal/forge-portal-web/`.
- **999-line file limit:** every newly created and modified Rust file in Wave 1A part 3 is strictly under 999 lines:
  - Largest in `src/rust/portal/forge-portal-web/`: `src/generate/application/document.rs` (405 lines), `src/generate/application/transport.rs` (269 lines), `tests/portal_assets.rs` (100 lines), `src/generate/mod.rs` (96 lines), `src/bin/forge-portal-assets.rs` (68 lines), `tests/binary.rs` (54 lines).
  - Largest modified outside `forge-portal-web`: `src/rust/forge-work-worker/src/consumer_cache_test.rs` (548 lines), `src/rust/forge-doc-tools/tests/bdd.rs` (359 lines), `src/rust/forge-asset-cook/src/bin/forge-asset-cook.rs` (307 lines), `src/rust/forge-work-worker/src/consumer_cache.rs` (292 lines).
  - *(Note: pre-existing `src/rust/portal/forge-ide-web-host/tests/consumer.rs` and `tests/consumer/work.rs` were moved verbatim as `R100` pure renames without modification.)*
- **Scope isolation:** `git diff --name-status -M origin/main..HEAD` confirms zero edits to `AGENT_WORK.md`, `dep_policy.yaml`, `forge-studio`, `game/`, `games/`, or `src/rust/forge-ide-web/src/playtest/*`; `src/relays/studio.rs`, `src/design/studio.rs`, and `src/design/playtest*.rs` moved untouched (`R100`) with `portal/forge-ide-web-host`.
- **Compilation / test execution:** intentionally **not run** in this round per standing restructure-only rule.

---

## Commit list (`feature/agy`, atop `origin/main` `62565396b`)

1. `ecca2cf50` — `refactor(portal): move forge-remote and forge-remote-https into src/rust/portal/ (Wave 1A part 3 step 1)`
2. `3d720b4e9` — `refactor(portal): move forge-ide into src/rust/portal/ (Wave 1A part 3 step 2)`
3. `cbd4f262a` — `feat(portal): extract forge-portal-web from forge-ide-web (Wave 1A part 3 step 3)`
4. `41771a2fb` — `refactor(portal): move forge-ide-web-host into src/rust/portal/ (Wave 1A part 3 step 4)`
5. *(this commit)* — `docs(wave1a): record Wave 1A part 3 portal rebase in FORGE_WAVE1A_PORTAL_DONE.md (Wave 1A part 3 step 5)`
