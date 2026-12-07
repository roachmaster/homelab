# `forge-ui-web`

Reusable browser boundary primitives for Forge web applications:

- `wasm` (always enabled, WASM-safe with zero native dependencies):
  `WasmWorkerCell<M>` and the `export_wasm_worker!` macro that exports the
  6-symbol bounded worker C ABI (`abi_version`, `reserve_input`,
  `dispatch_input`, `output_ptr`, `output_len`, `release_output`) for any
  [`forge_ui::WasmModel`] implementation.
- `generate` (opt-in `build-assets` feature): typed declarative `Document` and
  `Component` emitters, `SiteRoute`, validated YAML `Theme` tokens, typed
  `Transport` bindings with opt-in `WorkspaceCheckpoint`, audited `main.js` and
  `worker.js` emitters, and the `register_assets` registrar/factory bundle.

This crate owns reusable web syntax and worker ABI plumbing only. Application
routes, domain copy, and portal-specific hooks stay in consumer crates such as
`forge-portal-web`.
