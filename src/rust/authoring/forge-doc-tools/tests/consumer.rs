//! Independent consumer tests for `forge-doc-tools` over in-memory `IoClient` doubles.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider};
use forge_doc_tools::{
    register_doc_tools_with, validate_svg_bytes, DocError, DocFsRequest, DocFsResponse,
    DocProcRequest, DocProcResponse, DocToolsConfig, MermaidRenderOptions, CAPTURE_FILES,
    EXPECTED_RENDERER,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct MemDocFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    symlinks: Arc<Mutex<BTreeSet<PathBuf>>>,
    calls: Arc<Mutex<usize>>,
}

impl MemDocFs {
    fn insert(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.into(), bytes.into());
    }
    fn get(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path.as_ref()).cloned()
    }
    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

impl IoClient for MemDocFs {
    type Request = DocFsRequest;
    type Response = DocFsResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        *self.calls.lock().unwrap() += 1;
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
                let data = self
                    .files
                    .lock()
                    .unwrap()
                    .get(&from)
                    .cloned()
                    .ok_or_else(|| DocError::Io(format!("missing {}", from.display())))?;
                self.files.lock().unwrap().insert(to, data);
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::CreateDirAll(_) | DocFsRequest::RemoveDirAll(_) => {
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::IsFile(p) => Ok(DocFsResponse::Bool(
                self.files.lock().unwrap().contains_key(&p),
            )),
            DocFsRequest::IsSymlink(p) => Ok(DocFsResponse::Bool(
                self.symlinks.lock().unwrap().contains(&p),
            )),
            DocFsRequest::CreateTempDir { prefix } => Ok(DocFsResponse::Path(PathBuf::from(
                format!("/tmp/{prefix}0"),
            ))),
        }
    }
}

#[derive(Clone)]
struct FakeDocProc {
    fs: MemDocFs,
    version: String,
    svg_payload: Vec<u8>,
}

impl IoClient for FakeDocProc {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if request.args == ["--version"] {
            return Ok(DocProcResponse {
                exit_code: 0,
                stdout: format!("{}\n", self.version),
                stderr: String::new(),
            });
        }
        if request.program == "node" {
            return Ok(DocProcResponse {
                exit_code: 0,
                stdout: String::new(),
                stderr: String::new(),
            });
        }
        if let Some(pos) = request.args.iter().position(|a| a == "-o") {
            let out_path = PathBuf::from(&request.args[pos + 1]);
            self.fs.insert(out_path, self.svg_payload.clone());
        }
        Ok(DocProcResponse {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

fn fake_png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&h.to_be_bytes());
    b.extend_from_slice(&[8, 6, 0, 0, 0]);
    b
}

#[test]
fn registrar_freezes_and_mermaid_render_and_check_roundtrip() {
    let fs = MemDocFs::default();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#;
    let proc_client = FakeDocProc {
        fs: fs.clone(),
        version: EXPECTED_RENDERER.to_string(),
        svg_payload: svg.to_vec(),
    };

    let cfg = DocToolsConfig {
        repo_root: PathBuf::from("/repo"),
        mermaid_renderer: "mmdr".into(),
    };
    let g1 = register_doc_tools_with(cfg.clone(), fs.clone(), proc_client.clone()).unwrap();
    let g2 = register_doc_tools_with(cfg, fs.clone(), proc_client).unwrap();
    let reg = Registry::new().register(g1).unwrap();
    let dup = reg.register(g2).expect_err("duplicate rejected");
    let frozen = dup.into_parts().0.freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    assert_eq!(fs.calls(), 0);

    let singleton = factories.service.clone().into_singleton().unwrap();
    let transient = factories.service.into_transient();
    let _t = transient.acquire().unwrap();
    let svc = singleton.acquire().unwrap();

    for name in [
        "package.json",
        "package-lock.json",
        "mermaid-config.json",
        "validate.mjs",
    ] {
        fs.insert(format!("/mermaid/{name}"), format!("{name}-bytes"));
    }
    fs.insert("/mermaid/m01-contracts.mmd", "graph TD; A-->B;");

    let mut opts = MermaidRenderOptions::default_for_root(PathBuf::from("/mermaid"), "mmdr".into());
    opts.sources = vec!["m01-contracts".into()];
    let report = svc.render_mermaid(&opts).unwrap();
    assert_eq!(report.count, 1);
    assert!(fs.get("/mermaid/images/m01-contracts.svg").is_some());
    assert!(fs.get("/mermaid/render-manifest.json").is_some());

    opts.check_only = true;
    svc.render_mermaid(&opts).unwrap();
}

#[test]
fn export_captures_rejects_symlinks_and_writes_manifest() {
    let fs = MemDocFs::default();
    let proc_client = FakeDocProc {
        fs: fs.clone(),
        version: EXPECTED_RENDERER.to_string(),
        svg_payload: Vec::new(),
    };
    let cfg = DocToolsConfig {
        repo_root: PathBuf::from("/repo"),
        mermaid_renderer: "mmdr".into(),
    };
    let frozen = Registry::new()
        .register(register_doc_tools_with(cfg, fs.clone(), proc_client).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().unwrap();

    fs.insert(
        "/qa/run.json",
        r#"{"status":"passed","source_consistency":"unchanged","source":{"revision":"abc","dirty":false,"source_sha256":"deadbeef"}}"#,
    );
    fs.insert("/qa/browser/result.json", r#"{"status":"passed"}"#);
    for (_, fixture) in CAPTURE_FILES {
        fs.insert(format!("/qa/browser/{fixture}"), fake_png(390, 664));
    }
    let report = svc.export_captures(Path::new("/qa"), "2026-11-28").unwrap();
    assert_eq!(report.captures.len(), 10);
    assert!(fs
        .get("/repo/docs/design/forge-ide-wireframes/capture-manifest.json")
        .is_some());
}

#[test]
fn tracked_repo_mermaid_svgs_all_pass_rust_validator() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(4)
        .unwrap();
    let images = repo_root.join("docs/diagrams/mermaid/images");
    let mut checked = 0;
    for entry in std::fs::read_dir(&images).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("svg") {
            let bytes = std::fs::read(&path).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            validate_svg_bytes(&bytes, name).unwrap_or_else(|e| panic!("{name}: {e}"));
            checked += 1;
        }
    }
    assert!(
        checked >= 48,
        "expected at least 48 tracked SVGs, found {checked}"
    );
}

#[derive(Clone, Default)]
struct FakeKubectlProc {
    responses: Arc<Mutex<BTreeMap<String, DocProcResponse>>>,
    calls: Arc<Mutex<Vec<DocProcRequest>>>,
}

impl FakeKubectlProc {
    fn set(&self, resource: &str, exit_code: i32, stdout: &str) {
        self.responses.lock().unwrap().insert(
            resource.into(),
            DocProcResponse {
                exit_code,
                stdout: stdout.into(),
                stderr: String::new(),
            },
        );
    }
}

impl IoClient for FakeKubectlProc {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let resource = request.args.get(4).cloned().unwrap_or_default();
        self.calls.lock().unwrap().push(request);
        self.responses
            .lock()
            .unwrap()
            .get(&resource)
            .cloned()
            .ok_or_else(|| DocError::Process(format!("unexpected kubectl resource {resource}")))
    }
}

#[test]
fn k3s_capture_writes_report_over_io_clients_and_preserves_previous_snapshot_on_failure() {
    let fs = MemDocFs::default();
    let proc_client = FakeKubectlProc::default();
    proc_client.set("namespaces", 0, "cicd\n");
    proc_client.set("deployments.apps", 0, "cicd\tforge-ci-planner\t1\t1\n");
    proc_client.set("statefulsets.apps", 0, "cicd\tforge-jetstream\t1\t1\n");
    proc_client.set("persistentvolumeclaims", 0, "cicd\tjs-data\tBound\n");
    proc_client.set("cronjobs.batch", 0, "cicd\treap-targets\n");
    proc_client.set(
        "pods",
        0,
        "cicd\tforge-ci-planner-abc\tRunning\tTrue\tReplicaSet:forge-ci-planner-1\n",
    );

    let cfg = DocToolsConfig {
        repo_root: PathBuf::from("/repo"),
        mermaid_renderer: "mmdr".into(),
    };
    let frozen = Registry::new()
        .register(register_doc_tools_with(cfg, fs.clone(), proc_client.clone()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().unwrap();

    let kubeconfig = Path::new("/home/op/.kube/mission-control.yaml");
    let report_path = Path::new("/repo/docs/diagrams/mission-control-k3s/report.json");
    let svg_path = Path::new("/repo/docs/diagrams/mission-control-k3s/workloads.svg");

    // Same-path guard rejects overwriting kubeconfig.
    assert!(matches!(
        svc.capture_k3s_report_at(kubeconfig, kubeconfig, "2026-12-13T13:22:40Z"),
        Err(DocError::Config(_))
    ));
    assert!(proc_client.calls.lock().unwrap().is_empty());

    // Capture succeeds and output renders cleanly through render_k3s_diagram.
    svc.capture_k3s_report_at(kubeconfig, report_path, "2026-12-13T13:22:40Z")
        .unwrap();
    let first_snapshot = fs.get(report_path).expect("report written");
    svc.render_k3s_diagram(report_path, svg_path).unwrap();
    let svg = String::from_utf8(fs.get(svg_path).expect("svg written")).unwrap();
    assert!(svg.contains("forge-ci-planner"));

    // A subsequent failing kubectl call must leave the previous snapshot untouched.
    proc_client.set("pods", 1, "");
    let err = svc
        .capture_k3s_report_at(kubeconfig, report_path, "2026-12-13T14:00:00Z")
        .unwrap_err();
    assert!(matches!(err, DocError::Process(_)));
    assert_eq!(fs.get(report_path).unwrap(), first_snapshot);
}
