//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

use crate::mermaid::sha256_hex;
use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

const C_INK: &str = "#202833";
pub(super) const C_MUTED: &str = "#566372";
pub(super) const C_LINE: &str = "#cbd2da";
pub(super) const C_BG: &str = "#f4f6f8";
pub(super) const C_WHITE: &str = "#ffffff";
pub(super) const C_CHROME: &str = "#e9edf1";
pub(super) const C_SELECTED: &str = "#dce8f6";
pub(super) const C_BLUE: &str = "#295d92";
pub(super) const C_WARNING: &str = "#80591e";
pub(super) const C_WARNBG: &str = "#fff3d9";
pub(super) const C_GREEN: &str = "#316557";
pub(super) const C_DISABLED: &str = "#7b8692";

/// Output record for one generated wireframe sheet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]

pub struct WireframeRecord {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub text_nodes: usize,
    pub svg_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub png_sha256: Option<String>,
}

mod desktop_ready_view;
mod other_views;
#[path = "sheet/mod.rs"]
mod sheet;

pub use desktop_ready_view::desktop_ready;
pub use other_views::{desktop_partial, narrow_unavailable};
pub use sheet::{estimate_text_width, Sheet};

/// Write all 3 wireframe SVGs (and optional Inkscape 96-DPI PNG previews) through `IoClient` ports.
pub fn build_wireframes<F, P>(
    fs: &F,
    proc: &P,
    output_dir: &Path,
    render_pngs: bool,
) -> Result<Vec<WireframeRecord>, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    fs.execute(DocFsRequest::CreateDirAll(output_dir.to_path_buf()))?;
    type SheetBuilder = fn() -> Result<Sheet, DocError>;
    let specs: [(&str, SheetBuilder); 3] = [
        ("forge-ide-workbench-desktop", desktop_ready),
        ("forge-ide-workbench-partial", desktop_partial),
        ("forge-ide-workbench-narrow", narrow_unavailable),
    ];

    let mut records = Vec::new();
    for (stem, builder) in specs {
        let sheet = builder()?;
        let svg_bytes = sheet.finish().into_bytes();
        let svg_path = output_dir.join(format!("{stem}.svg"));
        fs.execute(DocFsRequest::WriteBytes {
            path: svg_path.clone(),
            bytes: svg_bytes.clone(),
        })?;

        let png_sha = if render_pngs {
            let png_path = output_dir.join(format!("{stem}.png"));
            let temp = match fs.execute(DocFsRequest::CreateTempDir {
                prefix: "forge-wireframe-render-".into(),
            })? {
                DocFsResponse::Path(p) => p,
                _ => return Err(DocError::Io("unexpected CreateTempDir response".into())),
            };
            let mut env = BTreeMap::new();
            env.insert(
                "INKSCAPE_PROFILE_DIR".into(),
                temp.to_string_lossy().into_owned(),
            );
            env.insert("XDG_CACHE_HOME".into(), temp.to_string_lossy().into_owned());
            let resp = proc.execute(DocProcRequest {
                program: "inkscape".into(),
                args: vec![
                    svg_path.to_string_lossy().into_owned(),
                    "--export-type=png".into(),
                    format!("--export-filename={}", png_path.display()),
                    "--export-dpi=96".into(),
                ],
                env_overrides: env,
            });
            let _ = fs.execute(DocFsRequest::RemoveDirAll(temp));
            let resp = resp?;
            if resp.exit_code != 0 {
                return Err(DocError::Process(format!(
                    "inkscape PNG export failed (exit {}): {}",
                    resp.exit_code,
                    resp.stderr.trim()
                )));
            }
            let png_bytes = match fs.execute(DocFsRequest::ReadBytes(png_path))? {
                DocFsResponse::Bytes(b) => b,
                _ => return Err(DocError::Io("unexpected ReadBytes response".into())),
            };
            Some(sha256_hex(&png_bytes))
        } else {
            None
        };

        records.push(WireframeRecord {
            name: stem.to_string(),
            width: sheet.w,
            height: sheet.h,
            text_nodes: sheet.text_count,
            svg_sha256: sha256_hex(&svg_bytes),
            png_sha256: png_sha,
        });
    }

    Ok(records)
}
