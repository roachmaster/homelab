//! Architecture proposal PDF builders (port of `build_forge_ide_ui_pdf.py` and
//! `build_remote_ide_pdf.py` sharing unified PDF 1.4 layout helpers and SVG verification).

mod build;
mod forge_ide_ui;
mod kind;
mod layout;
mod remote_ide;

pub use build::build_proposal_pdf;
pub use forge_ide_ui::build_forge_ide_ui_doc;
pub use kind::{ProposalKind, ProposalPdfReport};
pub use remote_ide::build_remote_ide_doc;
