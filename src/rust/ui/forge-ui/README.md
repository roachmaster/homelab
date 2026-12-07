# `forge-ui`

Portable, IDE-agnostic UI view-model bindings, worker framing envelopes, and
bounded pagination primitives for Forge web applications.

Normal dependencies are restricted to `forge-macros` and `serde`: no DOM, HTTP,
TLS, filesystem, or asynchronous runtime code belongs in this crate. It compiles
identically for native unit tests and `wasm32-unknown-unknown` workers while
preserving workspace-wide `unsafe_code = "forbid"`.

## Modules

- `frame`: Worker ABI framing envelopes (`InputFrame`, `OutputFrame`),
  `WasmModel` / `RenderView` traits, bounded output writer
  (`BoundedFrameWriter`), transport `FailureKind`, and wire-size constants.
- `view`: Generic presentation bindings (`ViewModel<A, F, C, R>`, text, select,
  button, input, checkbox, list/row, table, badge, timeline, flow diagram,
  metric cards, pane, source, transcript) and the `ViewModelBindings` trait.
- `paging`: Bounded query filtering (`BoundedQuery`), local pagination windows
  (`RowWindow`, `RowPage`), JSON row-cost estimation, and hierarchy inclusion.
