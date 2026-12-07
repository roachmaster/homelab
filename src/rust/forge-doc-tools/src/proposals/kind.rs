//! Proposal kind selection and build report types.

use crate::ports::DocError;
use serde::Serialize;

pub(super) const UI_DIAGRAMS: &[&str] = &[
    "m19-ui-layout",
    "m20-ui-build-runtime",
    "m21-ui-request",
    "m22-ui-state",
    "m24-ui-contracts",
    "m23-ui-trust",
];

pub(super) const REMOTE_DIAGRAMS: &[&str] = &[
    "m13-remote-ide-context",
    "m14-remote-ide-components",
    "m15-remote-ide-contracts",
    "m16-remote-ide-request",
    "m17-remote-ide-bootstrap",
];

/// Selects which architecture proposal PDF to build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalKind {
    ForgeIdeUi,
    RemoteIde,
}

impl ProposalKind {
    pub fn from_name(name: &str) -> Result<Self, DocError> {
        match name {
            "forge-ide-ui" => Ok(Self::ForgeIdeUi),
            "remote-ide" => Ok(Self::RemoteIde),
            other => Err(DocError::Config(format!(
                "unknown proposal kind {other:?} (expected forge-ide-ui or remote-ide)"
            ))),
        }
    }

    pub fn diagrams(self) -> &'static [&'static str] {
        match self {
            Self::ForgeIdeUi => UI_DIAGRAMS,
            Self::RemoteIde => REMOTE_DIAGRAMS,
        }
    }

    pub fn default_filename(self) -> &'static str {
        match self {
            Self::ForgeIdeUi => "forge-ide-ui.pdf",
            Self::RemoteIde => "remote-ide-proposal.pdf",
        }
    }
}

/// Summary returned after building a proposal PDF.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProposalPdfReport {
    pub proposal: String,
    pub output_path: String,
    pub pages: usize,
    pub diagrams_checked: usize,
    pub pdf_sha256: String,
}
