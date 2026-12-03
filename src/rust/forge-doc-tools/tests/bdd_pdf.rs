use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::InstanceProvider;
use forge_doc_tools::{
    register_doc_tools_with, DocError, DocFsRequest, DocFsResponse, DocProcRequest,
    DocProcResponse, DocToolsConfig, ProposalKind, ProposalPdfReport, WireframeRecord,
};
use forge_scene::bdd::{verify, Steps};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const FEATURE: &str = include_str!("../../forge-scene/features/forge_doc_pdf.feature");

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    seq: Arc<AtomicUsize>,
}

impl MemFs {
    fn put(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.into(), bytes.into());
    }

    fn get(&self, path: &Path) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path).cloned()
    }
}

impl IoClient for MemFs {
    type Request = DocFsRequest;
    type Response = DocFsResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            DocFsRequest::ReadBytes(p) => self
                .files
                .lock()
                .unwrap()
                .get(&p)
                .cloned()
                .map(DocFsResponse::Bytes)
                .ok_or_else(|| DocError::Io(format!("missing {}", p.display()))),
            DocFsRequest::WriteBytes { path, bytes } => {
                self.files.lock().unwrap().insert(path, bytes);
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::CopyFile { from, to } => {
                let b = self
                    .files
                    .lock()
                    .unwrap()
                    .get(&from)
                    .cloned()
                    .ok_or_else(|| DocError::Io(format!("missing {}", from.display())))?;
                self.files.lock().unwrap().insert(to, b);
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::CreateDirAll(_) => Ok(DocFsResponse::Unit),
            DocFsRequest::IsFile(p) => Ok(DocFsResponse::Bool(
                self.files.lock().unwrap().contains_key(&p),
            )),
            DocFsRequest::IsSymlink(_) => Ok(DocFsResponse::Bool(false)),
            DocFsRequest::CreateTempDir { prefix } => {
                let id = self.seq.fetch_add(1, Ordering::Relaxed);
                Ok(DocFsResponse::Path(PathBuf::from(format!(
                    "/tmp/{prefix}{id}"
                ))))
            }
            DocFsRequest::RemoveDirAll(_) => Ok(DocFsResponse::Unit),
        }
    }
}

#[derive(Clone, Default)]
struct FakeInkscape {
    fs: MemFs,
}

impl IoClient for FakeInkscape {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        for arg in &request.args {
            if let Some(out) = arg.strip_prefix("--export-filename=") {
                self.fs.put(out, b"FAKE_RENDERED_OUTPUT");
            }
        }
        Ok(DocProcResponse {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

#[derive(Default)]
struct World {
    fs: MemFs,
    wireframes: Vec<WireframeRecord>,
    ui_report: Option<ProposalPdfReport>,
    remote_report: Option<ProposalPdfReport>,
    err: Option<String>,
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given(
            "a caller can invoke wireframe generation over in-memory filesystem and Inkscape ports",
            |w, _| {
                w.fs = MemFs::default();
                Ok(())
            },
        )
        .when(
            "the caller builds the three Forge IDE workbench wireframe sheets",
            |w, _| {
                let proc = FakeInkscape { fs: w.fs.clone() };
                let group = register_doc_tools_with(
                    DocToolsConfig {
                        repo_root: PathBuf::from("/repo"),
                        mermaid_renderer: "mmdr".into(),
                    },
                    w.fs.clone(),
                    proc,
                )
                .map_err(|e| e.to_string())?;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), factories) = frozen.into_factories();
                let provider = factories.service.into_singleton().map_err(|e| e.to_string())?;
                let svc = provider.acquire().map_err(|e| e.to_string())?;
                w.wireframes = svc
                    .build_wireframes(Path::new("/out/wireframes"), true)
                    .map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .then(
            "all three SVG documents and PNG digests are produced with bounded text counts",
            |w, _| {
                if w.wireframes.len() == 3
                    && w.wireframes
                        .iter()
                        .all(|r| r.text_nodes > 20 && r.png_sha256.is_some())
                {
                    Ok(())
                } else {
                    Err(format!("unexpected wireframes: {:?}", w.wireframes))
                }
            },
        )
        .given(
            "a caller can supply canonical Mermaid SVGs with CSS rgba paint attributes",
            |w, _| {
                w.fs = MemFs::default();
                for name in ProposalKind::ForgeIdeUi
                    .diagrams()
                    .iter()
                    .chain(ProposalKind::RemoteIde.diagrams().iter())
                {
                    w.fs.put(
                        format!("/repo/docs/architecture/diagrams/mermaid/images/{name}.svg"),
                        r#"<svg xmlns="http://www.w3.org/2000/svg"><rect fill="rgba(23, 108, 104, 0.5)"/></svg>"#,
                    );
                }
                Ok(())
            },
        )
        .when(
            "the caller builds both the Forge IDE UI report and Remote IDE proposal PDFs",
            |w, _| {
                let proc = FakeInkscape { fs: w.fs.clone() };
                let group = register_doc_tools_with(
                    DocToolsConfig {
                        repo_root: PathBuf::from("/repo"),
                        mermaid_renderer: "mmdr".into(),
                    },
                    w.fs.clone(),
                    proc,
                )
                .map_err(|e| e.to_string())?;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), factories) = frozen.into_factories();
                let provider = factories.service.into_singleton().map_err(|e| e.to_string())?;
                let svc = provider.acquire().map_err(|e| e.to_string())?;
                w.ui_report = Some(
                    svc.build_proposal_pdf(ProposalKind::ForgeIdeUi, None, true)
                        .map_err(|e| e.to_string())?,
                );
                w.remote_report = Some(
                    svc.build_proposal_pdf(ProposalKind::RemoteIde, None, true)
                        .map_err(|e| e.to_string())?,
                );
                Ok(())
            },
        )
        .then(
            "valid PDF 1.4 documents are written with the expected page counts and normalized SVG colors",
            |w, _| {
                let ui = w.ui_report.as_ref().ok_or("missing ui report")?;
                let rem = w.remote_report.as_ref().ok_or("missing remote report")?;
                let ui_bytes = w
                    .fs
                    .get(Path::new("/repo/docs/architecture/proposals/forge-ide-ui.pdf"))
                    .ok_or("missing ui pdf")?;
                let rem_bytes = w
                    .fs
                    .get(Path::new("/repo/docs/architecture/proposals/remote-ide-proposal.pdf"))
                    .ok_or("missing remote pdf")?;
                if ui.pages == 8
                    && ui.diagrams_checked == 6
                    && rem.pages == 6
                    && rem.diagrams_checked == 5
                    && ui_bytes.starts_with(b"%PDF-1.4\n")
                    && rem_bytes.starts_with(b"%PDF-1.4\n")
                {
                    Ok(())
                } else {
                    Err(format!("unexpected reports: {ui:?} / {rem:?}"))
                }
            },
        )
        .given(
            "a caller can supply a repository missing a required Mermaid diagram SVG",
            |w, _| {
                w.fs = MemFs::default();
                Ok(())
            },
        )
        .when(
            "the caller attempts to build the Remote IDE proposal PDF",
            |w, _| {
                let proc = FakeInkscape { fs: w.fs.clone() };
                let group = register_doc_tools_with(
                    DocToolsConfig {
                        repo_root: PathBuf::from("/repo"),
                        mermaid_renderer: "mmdr".into(),
                    },
                    w.fs.clone(),
                    proc,
                )
                .map_err(|e| e.to_string())?;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), factories) = frozen.into_factories();
                let provider = factories.service.into_singleton().map_err(|e| e.to_string())?;
                let svc = provider.acquire().map_err(|e| e.to_string())?;
                w.err = svc
                    .build_proposal_pdf(ProposalKind::RemoteIde, None, true)
                    .err()
                    .map(|e| e.to_string());
                Ok(())
            },
        )
        .then(
            "the builder refuses with a missing canonical SVG error",
            |w, _| {
                if w.err
                    .as_deref()
                    .is_some_and(|e| e.contains("Missing canonical SVG"))
                {
                    Ok(())
                } else {
                    Err(format!("expected missing SVG error, got {:?}", w.err))
                }
            },
        )
}

#[test]
fn bdd_forge_doc_pdf() {
    let report = verify(FEATURE, &steps()).expect("forge_doc_pdf.feature must pass");
    assert_eq!(report.scenarios, 3);
}
