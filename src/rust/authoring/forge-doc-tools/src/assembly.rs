//! Effect-free S2 bootstrap registrar and typed factories for `forge-doc-tools`.

use crate::captures::{export_captures, CaptureExportReport};
use crate::mermaid::{render_mermaid, MermaidRenderOptions, MermaidRenderReport};
use crate::ports::{
    DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse, SystemDocFs,
};
use crate::process::SystemDocProcess;
use crate::proposals::{build_proposal_pdf, ProposalKind, ProposalPdfReport};
use crate::wireframes::{build_wireframes, WireframeRecord};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, Singleton, Transient};
use std::path::{Path, PathBuf};

pub const DOC_TOOLS_GROUP: &str = "forge.doc_tools.runtime";
pub const DOC_TOOLS_BINDING: &str = "forge.doc_tools.runtime.factory";

/// Validated startup configuration for `forge-doc-tools`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocToolsConfig {
    pub repo_root: PathBuf,
    pub mermaid_renderer: String,
}

impl DocToolsConfig {
    pub fn validate(&self) -> Result<(), DocError> {
        if self.repo_root.as_os_str().is_empty() {
            return Err(DocError::Config("repo_root must not be empty".into()));
        }
        if self.mermaid_renderer.trim().is_empty() {
            return Err(DocError::Config(
                "mermaid_renderer must not be empty".into(),
            ));
        }
        Ok(())
    }
}

/// Constructed documentation tools runtime wired over `IoClient` ports.
#[derive(Clone, Debug)]
pub struct DocToolsService<F, P> {
    config: DocToolsConfig,
    fs: F,
    process: P,
}

impl<F, P> DocToolsService<F, P>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    pub fn new(config: DocToolsConfig, fs: F, process: P) -> Self {
        Self {
            config,
            fs,
            process,
        }
    }

    pub fn render_mermaid(
        &self,
        options: &MermaidRenderOptions,
    ) -> Result<MermaidRenderReport, DocError> {
        render_mermaid(&self.fs, &self.process, options)
    }

    pub fn export_captures(
        &self,
        run_dir: &Path,
        reviewed_on: &str,
    ) -> Result<CaptureExportReport, DocError> {
        export_captures(&self.fs, run_dir, &self.config.repo_root, reviewed_on)
    }

    /// Capture an allowlisted K3s cluster inventory report through `kubectl`
    /// over the injected process and filesystem `IoClient` ports.
    pub fn capture_k3s_report(&self, kubeconfig: &Path, output: &Path) -> Result<(), DocError> {
        let captured_at_utc = crate::k3s::now_utc_iso();
        self.capture_k3s_report_at(kubeconfig, output, &captured_at_utc)
    }

    /// Capture an allowlisted K3s cluster inventory report with an explicit
    /// UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`), preserving deterministic testing.
    pub fn capture_k3s_report_at(
        &self,
        kubeconfig: &Path,
        output: &Path,
        captured_at_utc: &str,
    ) -> Result<(), DocError> {
        if kubeconfig.as_os_str().is_empty() {
            return Err(DocError::Config(
                "K3s kubeconfig path must not be empty".into(),
            ));
        }
        if output.as_os_str().is_empty() {
            return Err(DocError::Config("K3s output path must not be empty".into()));
        }
        if kubeconfig == output {
            return Err(DocError::Config(
                "K3s kubeconfig and report output must have different paths".into(),
            ));
        }
        let json = crate::k3s::capture(&self.process, kubeconfig, captured_at_utc)?;
        match self.fs.execute(DocFsRequest::WriteBytes {
            path: output.into(),
            bytes: json.into_bytes(),
        })? {
            DocFsResponse::Unit => Ok(()),
            _ => Err(DocError::Io(
                "K3s report write returned an unexpected response".into(),
            )),
        }
    }

    /// Render the workload inventory without contacting the cluster.
    pub fn render_k3s_diagram(&self, report: &Path, output: &Path) -> Result<(), DocError> {
        self.render_k3s_report(report, output, crate::k3s::render)
    }

    /// Render Mission Control's component roles with captured readiness and storage.
    pub fn render_k3s_components(&self, report: &Path, output: &Path) -> Result<(), DocError> {
        self.render_k3s_report(report, output, crate::k3s::render_components)
    }

    /// Render an explicitly directed component graph against the resource report.
    pub fn render_k3s_dag(
        &self,
        report: &Path,
        topology: &Path,
        output: &Path,
    ) -> Result<(), DocError> {
        if topology == output {
            return Err(DocError::Config(
                "K3s topology and SVG must have different paths".into(),
            ));
        }
        self.render_k3s_report(report, output, |bytes| {
            let graph = self.read_k3s_input(topology)?;
            crate::k3s::render_dag(bytes, &graph)
        })
    }

    fn read_k3s_input(&self, input: &Path) -> Result<Vec<u8>, DocError> {
        match self.fs.execute(DocFsRequest::ReadBytes(input.into()))? {
            DocFsResponse::Bytes(bytes) => Ok(bytes),
            _ => Err(DocError::Io(
                "K3s input read returned an unexpected response".into(),
            )),
        }
    }

    fn render_k3s_report(
        &self,
        report: &Path,
        output: &Path,
        render: impl FnOnce(&[u8]) -> Result<String, DocError>,
    ) -> Result<(), DocError> {
        if report == output {
            return Err(DocError::Config(
                "K3s report and SVG must have different paths".into(),
            ));
        }
        let bytes = self.read_k3s_input(report)?;
        let svg = render(&bytes)?;
        let result = self.fs.execute(DocFsRequest::WriteBytes {
            path: output.into(),
            bytes: svg.into_bytes(),
        })?;
        match result {
            DocFsResponse::Unit => Ok(()),
            _ => Err(DocError::Io(
                "K3s SVG write returned an unexpected response".into(),
            )),
        }
    }

    pub fn build_wireframes(
        &self,
        output_dir: &Path,
        render_pngs: bool,
    ) -> Result<Vec<WireframeRecord>, DocError> {
        build_wireframes(&self.fs, &self.process, output_dir, render_pngs)
    }

    pub fn build_proposal_pdf(
        &self,
        kind: ProposalKind,
        output_path: Option<&Path>,
        export_diagram_pdfs: bool,
    ) -> Result<ProposalPdfReport, DocError> {
        build_proposal_pdf(
            &self.fs,
            &self.process,
            &self.config.repo_root,
            kind,
            output_path,
            export_diagram_pdfs,
        )
    }
}

/// Factory creating `DocToolsService<F, P>` after registry freeze.
#[derive(Clone, Debug)]
pub struct DocToolsFactory<F, P> {
    config: DocToolsConfig,
    fs: F,
    process: P,
}

impl<F, P> DocToolsFactory<F, P>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError> + Clone,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError> + Clone,
{
    pub fn new(config: DocToolsConfig, fs: F, process: P) -> Self {
        Self {
            config,
            fs,
            process,
        }
    }

    pub fn into_singleton(self) -> Result<Singleton<DocToolsService<F, P>>, DocError> {
        Ok(Singleton::new(self.create()?))
    }

    pub fn into_transient(self) -> Transient<Self> {
        Transient::new(self)
    }
}

impl<F, P> Factory<DocToolsService<F, P>> for DocToolsFactory<F, P>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError> + Clone,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError> + Clone,
{
    type Error = DocError;

    fn create(&self) -> Result<DocToolsService<F, P>, Self::Error> {
        Ok(DocToolsService::new(
            self.config.clone(),
            self.fs.clone(),
            self.process.clone(),
        ))
    }
}

/// Generic factory group returned by `Frozen::into_factories()`.
#[derive(Clone, Debug)]
pub struct GenericDocToolsFactories<F, P> {
    pub service: DocToolsFactory<F, P>,
}

/// Production factory group backed by `SystemDocFs` and `SystemDocProcess`.
pub type DocToolsFactories = GenericDocToolsFactories<SystemDocFs, SystemDocProcess>;

/// Stage custom `IoClient`-backed `forge-doc-tools` factories (effect-free).
pub fn register_doc_tools_with<F, P>(
    config: DocToolsConfig,
    fs: F,
    process: P,
) -> Result<PreparedGroup<GenericDocToolsFactories<F, P>>, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError> + Clone,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        DOC_TOOLS_GROUP,
        &[DOC_TOOLS_BINDING],
        &[],
        GenericDocToolsFactories {
            service: DocToolsFactory::new(config, fs, process),
        },
    )
    .map_err(|e: RegistrationError| DocError::Config(e.to_string()))
}

/// Stage the production `forge-doc-tools` group (effect-free).
pub fn register_doc_tools(
    config: DocToolsConfig,
) -> Result<PreparedGroup<DocToolsFactories>, DocError> {
    register_doc_tools_with(config, SystemDocFs, SystemDocProcess)
}
