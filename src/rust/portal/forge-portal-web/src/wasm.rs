//! Raw worker-only ABI for the Forge Portal IDE WASM bundle (`/app.wasm`).
//!
//! All buffer handling runs inside memory-safe Rust (`forge_ui_web::WasmWorkerCell`):
//! exported pointer integers refer only to owned input/output Vec buffers.
//! Host order: reserve_input(len), copy exactly len bytes through memory.buffer,
//! dispatch_input(), copy output_ptr/output_len bytes, release_output(). Refresh
//! JavaScript memory views after every call; reentry returns 0, never panics.
//!
//! ABI 19 adds negotiated defect metadata for strict legacy browser compatibility.
//! ABI 18 adds negotiated stop-event attribution. ABI 17 added optional authenticated
//! MCP connection presence and active-view read-only refresh, separate from coding
//! worker readiness. ABI 16 adds correlation-scoped Jenkins CI/CD stages, per-agent
//! persistent branch state, interactive `FlowStageNode` stage dot controls, and
//! bounded Errors/Tests/Console stage inspection in `ViewModel`. ABI 15 adds
//! negotiated per-event retry progress, lifetime repair telemetry, and reusable
//! `FlowDiagramBinding` event-stream and pipeline stage diagrams in `ViewModel`.
//! ABI 14 added read-only main verification, repair and release projections.
//! ABI 13 added typed task organization and retired dormant Chat/Mail reducers,
//! diff bindings and legacy wire events while preserving inert snapshot data.
//! Deploy the generated script/HTML/CSS and WASM as one verified asset bundle;
//! this local ABI version is separate from the unchanged HTTP report protocol.

forge_ui_web::export_wasm_worker!(forge_ide_ui::UiModel);
