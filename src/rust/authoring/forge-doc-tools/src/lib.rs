//! Documentation tooling (`mermaid-render`, `export-captures`, `wireframes`, `proposal-pdf`)
//! wired through `forge-core` `IoClient` ports, `Factory` / `InstanceProvider`, and S2
//! `PreparedGroup` bootstrap registration.

pub mod assembly;
pub mod boot;
pub mod captures;
pub mod design_forge;
mod k3s;
#[path = "mermaid/mod.rs"]
pub mod mermaid;
pub mod pdf;
pub mod ports;
pub mod process;
pub mod proposals;
pub mod wireframes;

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
pub use pdf::{inkscape_compatible_svg, PdfDocument, PdfFont, PdfLink, PdfMetadata, PdfPage, Rgb};
pub use ports::{
    DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse, SystemDocFs,
};
pub use process::{FacadeDocProcess, SystemDocProcess};
pub use proposals::{
    build_forge_ide_ui_doc, build_proposal_pdf, build_remote_ide_doc, ProposalKind,
    ProposalPdfReport,
};
pub use wireframes::{
    build_wireframes, desktop_partial, desktop_ready, estimate_text_width, narrow_unavailable,
    Sheet, WireframeRecord,
};
