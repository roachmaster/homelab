# Forge Wave 1A Part 1 — Extract `ui/` (`forge-ui`, `forge-ui-web`)

- **Branch:** `feature/agy`
- **Base revision (`origin/main`):** `ccfb3a1c50e2f24beef92eb049e0c455c9b68fa2`
- **Scope:** Wave 1A part 1 ONLY — extract reusable UI view-model, sanitized Markdown, declarative web emitter, and WASM worker ABI infrastructure out of `forge-ide-ui` and `forge-ide-web` into `src/rust/ui/forge-ui` and `src/rust/ui/forge-ui-web`.
- **Out-of-scope / untouched:** `forge-web-host`, `portal/` moves, `studio/` migration, `forge-ide-web/src/playtest/*`, `game/` and `games/`, `forge-ci-verifier`, `dep_policy.yaml`, and `AGENT_WORK.md`.
- **Build/test policy for this round:** Restructure only — **no `cargo build` or `cargo test` was executed in this round** (per standing instruction). All public paths are preserved through re-export shims.

---

## What moved where (per step)

### Step 1 — Create `src/rust/ui/forge-ui` (`ba8b08fb6`)

- **Workspace wiring:**
  - `src/rust/Cargo.toml`: added `"ui/forge-ui"` to `[workspace] members` and `forge-ui = { path = "ui/forge-ui" }` to `[workspace.dependencies]`.
  - `src/rust/forge-ide-ui/Cargo.toml`: added `forge-ui.workspace = true`.
- **New crate (`src/rust/ui/forge-ui`):**
  - `Cargo.toml`: package `forge-ui`, normal dependencies `forge-macros` + `serde` only (`serde_json` dev-only), inherits `[lints] workspace = true` (`unsafe_code = "forbid"`).
  - `README.md`: crate boundaries and dependency contract.
  - `src/lib.rs`: crate root exposing `frame`, `paging`, `view` and top-level re-exports.
  - `src/frame.rs` (295 lines): extracted generic worker framing & envelope plumbing from `forge-ide-ui` (`WasmModel`, `RenderView`, `InputFrame<E>`, `OutputFrame<V, F, S>`, `BoundedFrameWriter`, `FrameError`, `FailureKind`, `is_valid_token`, `failure_label`, `PROTOCOL_VERSION`, `MAX_TEXT_BYTES`, `MAX_MESSAGE_BYTES`, `MAX_FILTER_BYTES`, `MAX_JS_INTEGER`).
  - `src/view.rs` (545 lines): extracted generic, parameterized view-model contracts from `forge-ide-ui/src/view.rs` (`ViewModel<RowAction, FilterAction, SelectionContext, Role>`, `ViewModelBindings`, `FlowDiagramBinding<A>`, `FlowStageNode<A>`, `TimelineBinding<A>`, `TimelineRow<A>`, `TranscriptBinding<R>`, `TranscriptMessage<R>`, `SourceBinding<C>`, `PaneBinding<C>`, `ButtonBinding<A>`, `InputBinding<A>`, `CheckboxBinding<A>`, `ListBinding<A>`, `RowView<A>`, `MetricCardsBinding<A>`, `MetricCard<A>`, plus concrete binding primitives `BadgeBinding`, `BadgeTone`, `BadgeView`, `FlowBranch`, `FlowBranchKind`, `FlowStageState`, `FlowTraceHop`, `MarkdownPreview`, `MetricProperty`, `MetricView`, `OptionView`, `Position`, `Property`, `QuotaView`, `RowIcon`, `RowSummary`, `SelectBinding`, `SourceSpan`, `TableBinding`, `TextBinding`, `TimeView`, `Tone`, `TranscriptRole`, `VisibilityBinding`).
  - `src/paging.rs` (219 lines): extracted generic bounded pagination and hierarchy-inclusion plumbing from `forge-ide-ui/src/model/projection/paging.rs` and `src/model/state.rs` (`BoundedQuery`, `RowWindow`, `RowPage<A>`, `included_ancestors`, `page_rows`, `row_cost`, `json_text_bytes`, `LIST_BYTE_BUDGET`, `PAGE_ROWS`).
- **Updated callers in `forge-ide-ui`:**
  - `src/error.rs`: added `impl From<forge_ui::FrameError> for UiError`.
  - `src/model/state.rs`: implemented `forge_ui::RenderView` and `forge_ui::WasmModel` for `UiModel`; delegated `BoundedQuery`, `RowWindow`, `failure_label`, and `MAX_JS_INTEGER` to `forge_ui`.
  - `src/validate.rs`: delegated `is_valid_token` check to `forge_ui::is_valid_token`.
  - `src/model/projection/{mod,pages,paging,render}.rs`: switched to `forge_ui::paging` primitives.

### Step 2 — Move sanitized Markdown renderer into `forge-ui` (`c821539a5`)

- Moved `src/rust/forge-ide-ui/src/markdown/render.rs` → `src/rust/ui/forge-ui/src/markdown/render.rs`.
- Moved `src/rust/forge-ide-ui/src/markdown/tests/mod.rs` → `src/rust/ui/forge-ui/src/markdown/tests/mod.rs`.
- Moved `src/rust/forge-ide-ui/src/markdown/tests/render.rs` → `src/rust/ui/forge-ui/src/markdown/tests/render.rs`.
- Removed `src/rust/forge-ide-ui/src/markdown/mod.rs` and added `src/rust/ui/forge-ui/src/markdown/mod.rs`.
- Exposed `pub mod markdown;` and `pub use markdown::{render_markdown, render_markdown_file};` from `src/rust/ui/forge-ui/src/lib.rs`, and updated `src/rust/ui/forge-ui/README.md`.

### Step 3 — Create `src/rust/ui/forge-ui-web` (`141100d56`)

- **Workspace wiring:**
  - `src/rust/Cargo.toml`: added `"ui/forge-ui-web"` to `[workspace] members` and `forge-ui-web = { path = "ui/forge-ui-web" }` to `[workspace.dependencies]`.
  - `src/rust/forge-ide-web/Cargo.toml`: added `forge-ui-web.workspace = true` and forwarded `build-assets = ["forge-ui-web/build-assets", ...]`.
- **New crate (`src/rust/ui/forge-ui-web`):**
  - `Cargo.toml`: package `forge-ui-web`, `default = []`, normal dependencies `forge-ui`, `serde`, `serde_json`; `build-assets` feature adding `dep:forge-core`, `dep:forge-template`, `dep:serde_yaml_ng`, `dep:sha2`; inherits `[lints] workspace = true` (`unsafe_code = "forbid"`).
  - `README.md`: crate boundaries and feature contract.
  - `src/lib.rs`: exposes `wasm` (`WasmWorkerCell`, `export_wasm_worker!`) unconditionally and `generate` (plus top-level emitter/registrar re-exports) under `#[cfg(feature = "build-assets")]`.
  - `src/wasm.rs` (265 lines): extracted generic `WasmWorkerCell<M: WasmModel>` and `export_wasm_worker!` macro from `forge-ide-web/src/wasm.rs`.
  - `src/generate/mod.rs`: reusable asset-generation facade.
  - `src/generate/assets.rs` (moved from `forge-ide-web/src/generate/assets.rs`): `register_assets`, `AssetBundle`, `AssetConfig`, `AssetError`, `AssetFactory`; added `leave_dialog` slot routing.
  - `src/generate/component/mod.rs` (880 lines) + `src/generate/component/validate.rs` (522 lines) (moved and split from `forge-ide-web/src/generate/component.rs`, 873 lines): declarative `Component` enum, `Document`, `component!` macro, `ButtonEmphasis`, `ListDetailNavigation`, `PanePosition`, `TextStyle`, and validation; renamed `PortalDocument` → `SiteRoute` (validated same-origin path value); added `Component::LeaveDialog`, `enter_editor` flag on `Button`, and `active_editor` flag on `Textarea`.
  - `src/generate/css.rs` (moved from `forge-ide-web/src/generate/css.rs`).
  - `src/generate/html.rs` (moved from `forge-ide-web/src/generate/html.rs`): made `pub fn emit`; emitted `SiteRoute::href()` escaped, `Component::LeaveDialog` (`data-leave-dialog`, `data-leave-stay`, `data-leave-confirm`), `data-enter-editor` on editor-trigger buttons, and `data-active-editor` on editor textareas.
  - `src/generate/javascript/{mod,main_dom,main_runtime,main_script,worker}.rs` (moved from `forge-ide-web/src/generate/javascript/`):
    - `main_dom.rs` / `main_runtime.rs`: replaced hardcoded Portal DOM IDs (`document-text`, `leave-confirmation`, `leave-stay`, `leave-confirm`, `open-document`) with generic `data-*` selectors (`[data-active-editor]`, `[data-leave-dialog]`, `[data-leave-stay]`, `[data-leave-confirm]`, `[data-enter-editor]`).
    - `worker.rs`: replaced hardcoded `/forge/v1/dispatch/workspace` with opt-in `CONFIG.workspace_checkpoint?.endpoint`, skipping workspace restore/checkpoint/navigation-flush network calls when unset.
  - `src/generate/theme.rs` (moved from `forge-ide-web/src/generate/theme.rs`).
  - `src/generate/transport.rs` (moved from `forge-ide-web/src/generate/transport.rs`): added `WorkspaceCheckpoint`, `Transport::workspace_checkpoint: Option<WorkspaceCheckpoint>`, and `Transport::minimal(...)`.
  - `src/generate/tests/{mod,html}.rs`: extracted generic HTML/route/validation unit tests from `forge-ide-web/src/generate/tests/html.rs`.
  - `ui/document.forge`, `ui/styles.yaml`, `ui/stylesheet.forge` (moved from `forge-ide-web/ui/`): replaced hardcoded Portal leave-confirmation `<dialog>` markup in `document.forge` with the generic `{{{leave_dialog}}}` slot.
- **Updated Portal declarations in `forge-ide-web`:**
  - `src/wasm.rs`: reduced from 151 lines to 23 lines (`forge_ui_web::export_wasm_worker!(forge_ide_ui::UiModel);`).
  - `src/generate/application/mod.rs`: defined Portal route constants `PORTAL_ROUTE_HOME`, `PORTAL_ROUTE_DESIGN`, `PORTAL_ROUTE_AUTONOMOUS_AGENTS`.
  - `src/generate/application/document.rs`: declared Portal's `open-document` (`editor_trigger`), `document-text` (`editor_textarea`), and `leave-confirmation` (`leave_dialog`) components explicitly in Portal's document tree.
  - `src/generate/application/transport.rs`: opted into `workspace_checkpoint: Some(WorkspaceCheckpoint::new("/forge/v1/dispatch/workspace"))`.
  - `src/generate/tests/html.rs`: narrowed to Portal-specific route/component shim checks.
  - `tests/generation.rs`: added `workspace_checkpoint: None` in two test `Transport` struct literals.

### Step 4 — Non-IDE second-page reusability proof (`de6633228`)

- Added `src/rust/ui/forge-ui-web/tests/second_page.rs` (558 lines), a source-level test fixture implementing a standalone "Service Status" page (`StatusPageModel`) built strictly from `forge_ui` and `forge_ui_web` primitives (plus `serde`/`serde_json`, and `forge_core`/`sha2` behind `#[cfg(feature = "build-assets")]`) with **zero `forge-ide*` imports or references**:
  - `second_page_model_drives_wasm_worker_cell_without_ide_crates`: exercises `WasmModel` + `WasmWorkerCell` JSON framing round-trip, Markdown rendering via `forge_ui::render_markdown`, and bounded `ViewModel` projection.
  - `second_page_model_enforces_frame_clock_and_binding_traits`: verifies `RenderView`, `ViewModelBindings`, and `FrameError::InvalidClock` rejection.
  - `asset_bundle::non_ide_second_page_builds_deterministic_assets_from_ui_primitives_only` (`#[cfg(feature = "build-assets")]`): registers a standalone `AssetConfig` via `forge_ui_web::register_assets`, verifies deterministic 5-file bundle output, manifest SHA-256 digests, HTML escaping, DOM id alignment against `ViewModel` bindings, CSS token emission, `workspace_checkpoint` omission in `worker.js`, and safe `main.js` invariants.
  - `asset_bundle::standalone_component_emitter_escapes_second_page_fragment` (`#[cfg(feature = "build-assets")]`): verifies `forge_ui_web::component!` and `emit_html` escaping.

---

## What stayed and why

### Stayed in `src/rust/forge-ide-ui`

- **`src/model/`** (`UiModel`, `Phase`, `Output`, `agents/*`, `bookmark.rs`, `dispatch.rs`, `edit.rs`, `source.rs`, `projection/{format,pages,render}.rs`, `state.rs`, tests): Portal IDE domain state machine (Agents workflow/CI-CD/delivery/triage/review/repair, Workbench file explorer/editor/outline/problems, bookmarks, and projections).
- **`src/protocol/`** (`contracts.rs`, `legacy.rs`, `usage.rs`, `work/*`, tests): Portal IDE wire contracts (`Catalog`, `WorkspaceSnapshot`, `WorkbenchBookmark`, `UiEvent`, `UiEffect`, `WorkRequest`/`WorkResponse`, `UsageRequest`/`UsageResponse`, and retained inert `ChatSnapshot` / `MailNavigationSnapshot` / `LegacyIgnored` legacy compatibility types).
- **`src/view.rs` (Portal action & context types):** `SelectionContext`, `RowAction`, `FilterAction`, `AGENT_FINDING_CHECKBOX_IDS` — all Portal-specific action variants and selection identities.
- **`src/shape.rs`, `src/validate.rs`, `src/error.rs` (`UiError`):** Portal source-shape inventory, catalog/report validation, and Portal-specific error taxonomy.

### Stayed in `src/rust/forge-ide-web`

- **`src/generate/application/`** (`mod.rs`, `document.rs`, `transport.rs`, `theme.rs`, `cicd.rs`, `delivery.rs`, `external_agents.rs`): Portal IDE authored component tree (including Portal's `open-document` editor trigger, `document-text` active editor, and `leave-confirmation` dialog), Portal route constants (`PORTAL_ROUTE_HOME`, `PORTAL_ROUTE_DESIGN`, `PORTAL_ROUTE_AUTONOMOUS_AGENTS`), Portal theme YAML, and Portal transport bindings (including opt-in `/forge/v1/dispatch/workspace` checkpointing and `ide.*`/`ui.session.*` destinations).
- **`src/bin/forge-ui-assets.rs`:** Portal asset-bundle CLI binary.
- **`src/wasm.rs`:** Portal's 1-line `forge_ui_web::export_wasm_worker!(forge_ide_ui::UiModel);` cdylib entrypoint (keeping `crate-type = ["rlib", "cdylib"]` and its documented `unsafe_code = "deny"` lint solely for WASM linker export attributes).
- **`src/playtest/`** (`mod.rs`, `abi.rs`, `asset.rs`, `collision.rs`, `level.rs`, `replay.rs`, `wire.rs`): untouched, explicitly out of scope for Wave 1A part 1.
- **`src/generate/tests/html.rs` and `tests/generation.rs`:** Portal-specific generation and regression tests.

---

## Re-export shims added

### `src/rust/forge-ide-ui`

1. **`src/rust/forge-ide-ui/src/lib.rs`**
   - `pub use forge_ui::{markdown, render_markdown, render_markdown_file, BoundedFrameWriter, FrameError, InputFrame, OutputFrame, RenderView, WasmModel};`
2. **`src/rust/forge-ide-ui/src/view.rs`**
   - Direct re-exports: `pub use forge_ui::view::{BadgeBinding, BadgeTone, BadgeView, FlowBranch, FlowBranchKind, FlowStageState, FlowTraceHop, MarkdownPreview, MetricProperty, MetricView, OptionView, Property, QuotaView, RowIcon, RowSummary, SelectBinding, TableBinding, TextBinding, TimeView, Tone, TranscriptRole, ViewModelBindings, VisibilityBinding};`
   - Specialized Portal type aliases preserving exact prior public type names:
     - `pub type ViewModel = forge_ui::view::ViewModel<RowAction, FilterAction, SelectionContext, ChatRole>;`
     - `pub type FlowDiagramBinding = forge_ui::view::FlowDiagramBinding<RowAction>;`
     - `pub type FlowStageNode = forge_ui::view::FlowStageNode<RowAction>;`
     - `pub type TimelineBinding = forge_ui::view::TimelineBinding<RowAction>;`
     - `pub type TimelineRow = forge_ui::view::TimelineRow<RowAction>;`
     - `pub type TranscriptBinding = forge_ui::view::TranscriptBinding<ChatRole>;`
     - `pub type TranscriptMessage = forge_ui::view::TranscriptMessage<ChatRole>;`
     - `pub type SourceBinding = forge_ui::view::SourceBinding<SelectionContext>;`
     - `pub type PaneBinding = forge_ui::view::PaneBinding<SelectionContext>;`
     - `pub type ButtonBinding = forge_ui::view::ButtonBinding<RowAction>;`
     - `pub type InputBinding = forge_ui::view::InputBinding<FilterAction>;`
     - `pub type CheckboxBinding = forge_ui::view::CheckboxBinding<FilterAction>;`
     - `pub type ListBinding = forge_ui::view::ListBinding<RowAction>;`
     - `pub type RowView = forge_ui::view::RowView<RowAction>;`
     - `pub type MetricCardsBinding = forge_ui::view::MetricCardsBinding<RowAction>;`
     - `pub type MetricCard = forge_ui::view::MetricCard<RowAction>;`
3. **`src/rust/forge-ide-ui/src/protocol/contracts.rs`**
   - `pub use forge_ui::frame::{FailureKind, MAX_FILTER_BYTES, MAX_MESSAGE_BYTES, MAX_TEXT_BYTES, PROTOCOL_VERSION};`
   - `pub use forge_ui::view::{Position, SourceSpan};`
   - `pub type Input = forge_ui::InputFrame<UiEvent>;`
4. **`src/rust/forge-ide-ui/src/model/projection/paging.rs`** (crate-internal shim)
   - `pub(super) use forge_ui::paging::{included_ancestors as included, page_rows as page};`
   - `#[cfg(test)] pub(super) use forge_ui::paging::{row_cost, LIST_BYTE_BUDGET};`
   - `pub(in crate::model) type RowPage = forge_ui::paging::RowPage<RowAction>;`
5. **`src/rust/forge-ide-ui/src/model/state.rs`** (crate-internal shim)
   - `pub(super) use forge_ui::frame::{failure_label, MAX_JS_INTEGER};`
   - `pub(super) use forge_ui::paging::{BoundedQuery, RowWindow};`

### `src/rust/forge-ide-web`

1. **`src/rust/forge-ide-web/src/lib.rs`**
   - `#[cfg(feature = "build-assets")] #[doc(hidden)] pub use forge_ui_web as __forge_ui_web;` (supports the Portal `component!` macro shim).
   - `pub use forge_ui_web::{export_wasm_worker, WasmWorkerCell};`
2. **`src/rust/forge-ide-web/src/generate/mod.rs`**
   - `pub use forge_ui_web::generate::{emit_html, html, register_assets, AssetBundle, AssetConfig, AssetError, AssetFactory, ButtonEmphasis, Component, Document, HeaderBinding, ListDetailNavigation, PanePosition, RequestBinding, RequestPolicy, SiteRoute, TextStyle, Theme, TimerBinding, Transport, WorkspaceCheckpoint};`
   - `pub type PortalDocument = SiteRoute;` (backwards-compatible alias for renamed `SiteRoute`).
   - `#[macro_export] macro_rules! component`: maps Portal route tokens (`Home`, `Design`, `AutonomousAgents`) in `brand_link`, `document_link`, and `navigation_link` arms to `PORTAL_ROUTE_*` constants and delegates all arms to `$crate::__forge_ui_web::component!`.

---

## Static checks verified (source-only; no cargo build/test)

- **Branch ownership:** all work committed on `feature/agy`.
- **Workspace `unsafe_code` policy:** `forge-ui` and `forge-ui-web` both inherit `[lints] workspace = true` (`unsafe_code = "forbid"`). The only `#[allow(unsafe_code)]` attributes in `src/rust/ui/` are inside the `export_wasm_worker!` macro body in `src/rust/ui/forge-ui-web/src/wasm.rs` solely for `#[unsafe(no_mangle)]` WASM export linker symbols expanded in consumer `cdylib` crates (such as `forge-ide-web`, which keeps its pre-existing `unsafe_code = "deny"`).
- **999-line file limit:** every newly created or moved Rust file under `src/rust/ui/` is strictly under 999 lines (largest is `src/rust/ui/forge-ui-web/src/generate/component/mod.rs` at 880 lines; `tests/second_page.rs` is 558 lines). `src/rust/forge-ide-web/tests/generation.rs` was pre-existing at 1,190 lines on `origin/main` and gained 2 lines (`workspace_checkpoint: None`).
- **Second-page isolation:** `grep` across `src/rust/ui/forge-ui-web/tests/second_page.rs` confirms zero `forge_ide` / `forge-ide` references.
- **Scope isolation:** `git diff --name-status origin/main..HEAD` confirms no edits to `AGENT_WORK.md`, `dep_policy.yaml`, `forge-ci-verifier`, `forge-ide-web/src/playtest/*`, `game/`, or `games/`.
- **Compilation / test execution:** intentionally **not run** in this round per standing restructure-only rule; verification builds and tests belong to the subsequent verification wave.

---

## Commit list (`feature/agy`, atop `origin/main` `ccfb3a1c5`)

1. `ba8b08fb6` — `feat(forge-ui): extract generic view-model and worker framing crate (Wave 1A step 1)`
2. `c821539a5` — `feat(forge-ui): move sanitized markdown renderer into forge-ui (Wave 1A step 2)`
3. `141100d56` — `feat(forge-ui-web): extract declarative web emitters and WASM worker ABI macro (Wave 1A step 3)`
4. `de6633228` — `test(forge-ui-web): add non-IDE second-page reusability fixture (Wave 1A step 4)`
5. *(this commit)* — `docs(wave1a): record Wave 1A part 1 UI extraction in FORGE_WAVE1A_UI_DONE.md (Wave 1A step 5)`
