//! Documentation tooling (`mermaid-render`, `export-captures`) wired through
//! `forge-core` `IoClient` ports, `Factory` / `InstanceProvider`, and S2
//! `PreparedGroup` bootstrap registration.

pub mod assembly;
pub mod captures;
pub mod mermaid;
pub mod ports;
pub mod process;

pub use assembly::{
    register_doc_tools, register_doc_tools_with, DocToolsConfig, DocToolsFactories,
    DocToolsFactory, GenericDocToolsFactories, DOC_TOOLS_BINDING, DOC_TOOLS_GROUP,
};
pub use captures::{
    export_captures, parse_png_dimensions, CaptureExportReport, CaptureRecord, CAPTURE_FILES,
    MAX_CAPTURE_BYTES, MIN_CAPTURE_BYTES,
};
pub use mermaid::{
    render_mermaid, sha256_hex, validate_svg_bytes, MermaidDiagramRecord, MermaidManifest,
    MermaidRenderOptions, MermaidRenderReport, EXPECTED_RENDERER, MERMAID_SOURCES,
};
pub use ports::{
    DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse, SystemDocFs,
};
pub use process::SystemDocProcess;
