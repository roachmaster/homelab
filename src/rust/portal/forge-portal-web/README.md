# `forge-portal-web`

Portal IDE web application crate built on top of [`forge-ui-web`](../../ui/forge-ui-web/README.md)
and [`forge-ide-ui`](../../forge-ide-ui/README.md).

## Responsibilities

- **WASM worker entry (`/app.wasm`):** `src/wasm.rs` exports the bounded 6-symbol
  worker C ABI for `forge_ide_ui::UiModel` via `forge_ui_web::export_wasm_worker!`.
- **Portal declarative UI & transport (`build-assets` feature):**
  - `src/generate/application/` owns Portal routes (`PORTAL_ROUTE_HOME`,
    `PORTAL_ROUTE_DESIGN`, `PORTAL_ROUTE_AUTONOMOUS_AGENTS`), `ide_document()`
    (including Portal's `open-document` editor trigger, `document-text` active
    editor, and `leave-confirmation` dialog), `ide_transport()` (opting into
    `/forge/v1/dispatch/workspace` checkpointing and `ide.*`/`ui.session.*`
    bindings), and `IDE_THEME`.
  - `src/generate/mod.rs` provides the `PortalDocument` route alias and Portal
    `component!` macro route shims delegating to `forge_ui_web::component!`.
  - `ui/theme.yaml` holds validated Portal theme tokens.
  - `src/bin/forge-portal-assets.rs` builds deterministic Portal asset bundles.

## Dependency contract

- Default and `wasm32-unknown-unknown` profiles have zero WASM-only dependency
  expansion and depend only on `forge-ide-ui` and `forge-ui-web`.
- Neither `forge-game-runtime` nor `sha2` is present in `forge-portal-web`'s
  default or `wasm32` profiles; playtest remains separate in `forge-ide-web`.
- Native asset generation (`forge-core` + `forge-ui-web/build-assets`) is opt-in
  behind the `build-assets` feature.
