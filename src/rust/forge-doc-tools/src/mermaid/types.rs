use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

use super::sources::MERMAID_SOURCES;

/// Options controlling one `mermaid-render` invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidRenderOptions {
    pub root: PathBuf,
    pub renderer: String,
    pub check_only: bool,
    pub png_dir: Option<PathBuf>,
    pub sources: Vec<String>,
}

impl MermaidRenderOptions {
    pub fn default_for_root(root: PathBuf, renderer: String) -> Self {
        Self {
            root,
            renderer,
            check_only: false,
            png_dir: None,
            sources: MERMAID_SOURCES.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}

/// Renderer metadata recorded in `render-manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidRendererMeta {
    pub name: String,
    pub version: String,
    pub installation: String,
    pub font: String,
    pub syntax_validator: String,
}

/// One rendered diagram entry in `render-manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidDiagramRecord {
    pub source: String,
    pub source_sha256: String,
    pub svg: String,
    pub svg_sha256: String,
}

/// Full `render-manifest.json` structure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidManifest {
    pub renderer: MermaidRendererMeta,
    pub inputs: BTreeMap<String, String>,
    pub diagrams: Vec<MermaidDiagramRecord>,
}

/// Summary returned by `render_mermaid`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidRenderReport {
    pub count: usize,
    pub check_only: bool,
    pub manifest: MermaidManifest,
}
