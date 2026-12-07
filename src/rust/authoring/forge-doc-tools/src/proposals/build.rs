//! Proposal PDF orchestration: SVG validation, optional Inkscape export, and write.

use super::forge_ide_ui::build_forge_ide_ui_doc;
use super::kind::{ProposalKind, ProposalPdfReport};
use super::remote_ide::build_remote_ide_doc;
use crate::mermaid::sha256_hex;
use crate::pdf::inkscape_compatible_svg;
use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Validate canonical Mermaid SVGs (normalizing `rgba(...)` via `inkscape_compatible_svg`),
/// optionally export diagram vector PDFs via Inkscape, and write the deterministic proposal PDF.
pub fn build_proposal_pdf<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    kind: ProposalKind,
    output_path: Option<&Path>,
    export_diagram_pdfs: bool,
) -> Result<ProposalPdfReport, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    let diagrams_dir = repo_root.join("docs/diagrams/mermaid/images");
    let temp = if export_diagram_pdfs {
        match fs.execute(DocFsRequest::CreateTempDir {
            prefix: "forge-proposal-pdf-".into(),
        })? {
            DocFsResponse::Path(p) => Some(p),
            _ => return Err(DocError::Io("unexpected CreateTempDir response".into())),
        }
    } else {
        None
    };

    let work_res = (|| -> Result<ProposalPdfReport, DocError> {
        for &name in kind.diagrams() {
            let src_svg = diagrams_dir.join(format!("{name}.svg"));
            if !matches!(
                fs.execute(DocFsRequest::IsFile(src_svg.clone()))?,
                DocFsResponse::Bool(true)
            ) {
                return Err(DocError::Validation(format!(
                    "Missing canonical SVG: {}",
                    src_svg.display()
                )));
            }
            let raw = match fs.execute(DocFsRequest::ReadBytes(src_svg))? {
                DocFsResponse::Bytes(b) => b,
                _ => return Err(DocError::Io("unexpected ReadBytes response".into())),
            };
            let text = std::str::from_utf8(&raw)
                .map_err(|_| DocError::Validation(format!("Invalid UTF-8 SVG: {name}.svg")))?;
            let normalized = inkscape_compatible_svg(text)?;

            if let Some(tmp_dir) = &temp {
                let compat_svg = tmp_dir.join(format!("{name}.svg"));
                let diag_pdf = tmp_dir.join(format!("{name}.pdf"));
                fs.execute(DocFsRequest::WriteBytes {
                    path: compat_svg.clone(),
                    bytes: normalized.into_bytes(),
                })?;
                let mut env = BTreeMap::new();
                env.insert("HOME".into(), tmp_dir.to_string_lossy().into_owned());
                let resp = proc.execute(DocProcRequest {
                    program: "inkscape".into(),
                    args: vec![
                        compat_svg.to_string_lossy().into_owned(),
                        "--export-type=pdf".into(),
                        format!("--export-filename={}", diag_pdf.display()),
                    ],
                    env_overrides: env,
                })?;
                if resp.exit_code != 0 {
                    return Err(DocError::Process(format!(
                        "inkscape PDF export failed for {name} (exit {}): {}",
                        resp.exit_code,
                        resp.stderr.trim()
                    )));
                }
            }
        }

        let doc = match kind {
            ProposalKind::ForgeIdeUi => build_forge_ide_ui_doc(),
            ProposalKind::RemoteIde => build_remote_ide_doc(),
        };
        let pdf_bytes = doc.to_bytes();
        let out: PathBuf = output_path.map(Path::to_path_buf).unwrap_or_else(|| {
            repo_root
                .join("docs/proposals")
                .join(kind.default_filename())
        });
        fs.execute(DocFsRequest::WriteBytes {
            path: out.clone(),
            bytes: pdf_bytes.clone(),
        })?;

        Ok(ProposalPdfReport {
            proposal: match kind {
                ProposalKind::ForgeIdeUi => "forge-ide-ui".into(),
                ProposalKind::RemoteIde => "remote-ide".into(),
            },
            output_path: out.to_string_lossy().into_owned(),
            pages: doc.pages.len(),
            diagrams_checked: kind.diagrams().len(),
            pdf_sha256: sha256_hex(&pdf_bytes),
        })
    })();

    if let Some(tmp_dir) = temp {
        let _ = fs.execute(DocFsRequest::RemoveDirAll(tmp_dir));
    }
    work_res
}
