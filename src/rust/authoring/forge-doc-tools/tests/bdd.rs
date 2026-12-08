//! `forge-scene` BDD bindings for `forge-doc-tools`.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_doc_tools::{
    register_doc_tools_with, CaptureExportReport, DocError, DocFsRequest, DocFsResponse,
    DocProcRequest, DocProcResponse, DocToolsConfig, MermaidRenderOptions, CAPTURE_FILES,
    EXPECTED_RENDERER,
};
use forge_scene::bdd::{ensure, verify, Steps};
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

#[derive(Clone, Default)]
struct FakeDocProc {
    fs: MemDocFs,
    version: Arc<Mutex<String>>,
    svg_payload: Arc<Mutex<Vec<u8>>>,
    calls: Arc<Mutex<usize>>,
}

impl FakeDocProc {
    fn set_version(&self, v: &str) {
        *self.version.lock().unwrap() = v.to_string();
    }
    fn set_svg(&self, bytes: &[u8]) {
        *self.svg_payload.lock().unwrap() = bytes.to_vec();
    }
    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

impl IoClient for FakeDocProc {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        *self.calls.lock().unwrap() += 1;
        if request.args == ["--version"] {
            return Ok(DocProcResponse {
                exit_code: 0,
                stdout: format!("{}\n", self.version.lock().unwrap()),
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
            self.fs
                .insert(out_path, self.svg_payload.lock().unwrap().clone());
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

#[derive(Default)]
struct World {
    fs: MemDocFs,
    proc: FakeDocProc,
    last_err: Option<DocError>,
    capture_report: Option<CaptureExportReport>,
}

impl World {
    fn reset_proc(&mut self) {
        self.proc = FakeDocProc {
            fs: self.fs.clone(),
            version: Arc::new(Mutex::new(EXPECTED_RENDERER.to_string())),
            svg_payload: Arc::new(Mutex::new(Vec::new())),
            calls: Arc::new(Mutex::new(0)),
        };
    }

    fn seed_mermaid(&self) {
        for name in [
            "package.json",
            "package-lock.json",
            "mermaid-config.json",
            "validate.mjs",
        ] {
            self.fs.insert(format!("/m/{name}"), name.as_bytes());
        }
        self.fs
            .insert("/m/m01-contracts.mmd", b"graph TD; A-->B;".to_vec());
    }
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given("the doc tools registrar can validate startup settings", |w, _| {
            w.reset_proc();
            Ok(())
        })
        .when("an empty mermaid renderer name is registered", |w, _| {
            let cfg = DocToolsConfig {
                repo_root: PathBuf::from("/repo"),
                mermaid_renderer: "  ".into(),
            };
            w.last_err = register_doc_tools_with(cfg, w.fs.clone(), w.proc.clone()).err();
            Ok(())
        })
        .then("startup staging fails and no port executes", |w, _| {
            ensure(w.last_err.is_some(), "expected config error")?;
            ensure(w.fs.calls() == 0, "expected 0 fs calls")?;
            ensure(w.proc.calls() == 0, "expected 0 proc calls")
        })
        .given(
            "the doc tools runner can inspect the mermaid renderer version",
            |w, _| {
                w.reset_proc();
                w.seed_mermaid();
                Ok(())
            },
        )
        .when("rendering runs with a renderer reporting {}", |w, args| {
            w.proc.set_version(&args[0]);
            let cfg = DocToolsConfig {
                repo_root: PathBuf::from("/repo"),
                mermaid_renderer: "mmdr".into(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools_with(cfg, w.fs.clone(), w.proc.clone()).unwrap())
                .unwrap()
                .freeze()
                .unwrap();
            let ((), f) = frozen.into_factories();
            let svc = f.service.create().unwrap();
            let mut opts = MermaidRenderOptions::default_for_root(PathBuf::from("/m"), "mmdr".into());
            opts.sources = vec!["m01-contracts".into()];
            w.last_err = svc.render_mermaid(&opts).err();
            Ok(())
        })
        .then("rendering fails with a version mismatch error", |w, _| {
            let msg = w.last_err.as_ref().map(|e| e.to_string()).unwrap_or_default();
            ensure(msg.contains("Expected mmdr 0.3.1"), "expected version mismatch")
        })
        .given(
            "the doc tools runner can validate generated SVG markup",
            |w, _| {
                w.reset_proc();
                w.seed_mermaid();
                Ok(())
            },
        )
        .when(
            "the renderer emits an SVG containing a script element",
            |w, _| {
                w.proc
                    .set_svg(br#"<svg xmlns="http://www.w3.org/2000/svg"><script/></svg>"#);
                let cfg = DocToolsConfig {
                    repo_root: PathBuf::from("/repo"),
                    mermaid_renderer: "mmdr".into(),
                };
                let frozen = Registry::new()
                    .register(register_doc_tools_with(cfg, w.fs.clone(), w.proc.clone()).unwrap())
                    .unwrap()
                    .freeze()
                    .unwrap();
                let ((), f) = frozen.into_factories();
                let svc = f.service.create().unwrap();
                let mut opts =
                    MermaidRenderOptions::default_for_root(PathBuf::from("/m"), "mmdr".into());
                opts.sources = vec!["m01-contracts".into()];
                w.last_err = svc.render_mermaid(&opts).err();
                Ok(())
            },
        )
        .then(
            "rendering fails and tracked SVG images stay untouched",
            |w, _| {
                ensure(w.last_err.is_some(), "expected validation failure")?;
                ensure(
                    w.fs.get("/m/images/m01-contracts.svg").is_none(),
                    "tracked SVG must stay untouched",
                )
            },
        )
        .given(
            "the doc tools runner can export passed QA fixture captures",
            |w, _| {
                w.reset_proc();
                w.fs.insert(
                    "/qa/run.json",
                    br#"{"status":"passed","source_consistency":"unchanged","source":{"revision":"abc","dirty":false,"source_sha256":"1234"}}"#.to_vec(),
                );
                w.fs.insert("/qa/browser/result.json", br#"{"status":"passed"}"#.to_vec());
                for (_, fixture) in CAPTURE_FILES {
                    w.fs.insert(format!("/qa/browser/{fixture}"), fake_png(390, 664));
                }
                Ok(())
            },
        )
        .when("a passed unchanged-source QA run is exported", |w, _| {
            let cfg = DocToolsConfig {
                repo_root: PathBuf::from("/repo"),
                mermaid_renderer: "mmdr".into(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools_with(cfg, w.fs.clone(), w.proc.clone()).unwrap())
                .unwrap()
                .freeze()
                .unwrap();
            let ((), f) = frozen.into_factories();
            let svc = f.service.create().unwrap();
            w.capture_report = Some(svc.export_captures(Path::new("/qa"), "2026-11-28").unwrap());
            Ok(())
        })
        .then(
            "all ten PNG assets and the provenance manifest are written",
            |w, _| {
                ensure(
                    w.capture_report.as_ref().map(|r| r.captures.len()) == Some(10),
                    "expected 10 captures",
                )?;
                ensure(
                    w.fs.get("/repo/docs/design/forge-ide-wireframes/capture-manifest.json")
                        .is_some(),
                    "manifest missing",
                )
            },
        )
        .given(
            "the doc tools runner can enforce QA pass status before export",
            |w, _| {
                w.reset_proc();
                w.fs.insert(
                    "/qa/run.json",
                    br#"{"status":"failed","source_consistency":"unchanged","source":{}}"#.to_vec(),
                );
                w.fs.insert("/qa/browser/result.json", br#"{"status":"passed"}"#.to_vec());
                Ok(())
            },
        )
        .when("an export is attempted for a failed QA run", |w, _| {
            let cfg = DocToolsConfig {
                repo_root: PathBuf::from("/repo"),
                mermaid_renderer: "mmdr".into(),
            };
            let frozen = Registry::new()
                .register(register_doc_tools_with(cfg, w.fs.clone(), w.proc.clone()).unwrap())
                .unwrap()
                .freeze()
                .unwrap();
            let ((), f) = frozen.into_factories();
            let svc = f.service.create().unwrap();
            w.last_err = svc.export_captures(Path::new("/qa"), "2026-11-28").err();
            Ok(())
        })
        .then(
            "export is rejected and no destination PNG is written",
            |w, _| {
                ensure(w.last_err.is_some(), "expected rejection")?;
                ensure(
                    w.fs.get("/repo/src/rust/applications/forge-portal-web/design/forge-ide-chat-phone.png")
                        .is_none(),
                    "no PNG should be written",
                )
            },
        )
}

#[test]
fn bdd_forge_doc_tools() {
    let report = verify(
        include_str!("../../forge-scene/features/forge_doc_tools.feature"),
        &steps(),
    )
    .expect("forge_doc_tools.feature must pass");
    assert_eq!(report.scenarios, 5);
}
