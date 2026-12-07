//! Offline integration coverage for `forge-design-forge` service (`load_store`, `assemble`,
//! `generate`, `repair`) over memory `IoClient` doubles.

use forge_core::io_client::IoClient;
use forge_doc_tools::design_forge::{
    register_design_forge_with, DesignForgeConfig, DesignForgeService, FsError, FsRequest,
    FsResponse, LlmError, LlmRequest, LlmResponse,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<String, String>>>,
}
impl MemFs {
    fn seed(&self, p: &str, c: &str) {
        self.files.lock().unwrap().insert(p.into(), c.into());
    }
    fn get(&self, p: &str) -> Option<String> {
        self.files.lock().unwrap().get(p).cloned()
    }
}
impl IoClient for MemFs {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;
    fn execute(&self, req: FsRequest) -> Result<FsResponse, FsError> {
        match req {
            FsRequest::ListDir(dir) => {
                let prefix = format!("{}/", dir.display());
                let mut entries: Vec<String> = self
                    .files
                    .lock()
                    .unwrap()
                    .keys()
                    .filter_map(|k| k.strip_prefix(&prefix).map(str::to_string))
                    .filter(|rest| !rest.contains('/'))
                    .collect();
                entries.sort();
                Ok(FsResponse::Entries(entries))
            }
            FsRequest::ReadText(p) => self
                .files
                .lock()
                .unwrap()
                .get(&p.display().to_string())
                .cloned()
                .map(FsResponse::Text)
                .ok_or_else(|| FsError(format!("missing {}", p.display()))),
            FsRequest::WriteText { path, content } => {
                self.files
                    .lock()
                    .unwrap()
                    .insert(path.display().to_string(), content);
                Ok(FsResponse::Unit)
            }
            FsRequest::AppendText { path, content } => {
                let mut map = self.files.lock().unwrap();
                map.entry(path.display().to_string())
                    .or_default()
                    .push_str(&content);
                Ok(FsResponse::Unit)
            }
            FsRequest::CreateDirAll(_) => Ok(FsResponse::Unit),
            FsRequest::Exists(p) => Ok(FsResponse::Bool(
                self.files
                    .lock()
                    .unwrap()
                    .contains_key(&p.display().to_string()),
            )),
        }
    }
}

#[derive(Clone)]
struct MemLlm(Arc<Mutex<VecDeque<Result<LlmResponse, LlmError>>>>);
impl MemLlm {
    fn new(items: Vec<Result<LlmResponse, LlmError>>) -> Self {
        Self(Arc::new(Mutex::new(VecDeque::from(items))))
    }
}
impl IoClient for MemLlm {
    type Request = LlmRequest;
    type Response = LlmResponse;
    type Error = LlmError;
    fn execute(&self, req: LlmRequest) -> Result<LlmResponse, LlmError> {
        match req {
            LlmRequest::EraseSlot { .. } => Ok(LlmResponse::SlotErased {
                http_status: Some(200),
                body: String::new(),
            }),
            LlmRequest::ChatCompletion { .. } => self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(LlmError::Transport("empty".into()))),
        }
    }
}

#[test]
fn design_forge_service_load_assemble_generate_and_repair_cover_paths() {
    let fs = MemFs::default();
    fs.seed("/design/glossary.json", r#"{"Port":"Synchronous seam"}"#);
    fs.seed("/design/rules.json", r#"{"rules":["Keep core pure"]}"#);
    fs.seed(
        "/design/crate.json",
        r#"{"package":"demo","edition":"2021","dependencies":[]}"#,
    );
    fs.seed(
        "/design/widget.json",
        r#"{
            "id":"widget",
            "kind":"struct",
            "file":"widget.rs",
            "summary":"A demo widget",
            "responsibilities":["Render value"],
            "signature":"pub fn widget() -> i32",
            "glossary":["Port"]
        }"#,
    );
    fs.seed(
        "/design/widget_b.json",
        r#"{
            "id":"widget_b",
            "kind":"struct",
            "file":"widget_b.rs",
            "summary":"Second widget",
            "responsibilities":["Wait for need"],
            "signature":"pub fn widget_b() -> i32"
        }"#,
    );

    let llm = MemLlm::new(vec![
        Ok(LlmResponse::Completion {
            content: "```rust\npub fn widget() -> i32 { 1 }\n```".into(),
            finish_reason: Some("stop".into()),
            elapsed_secs: 0.1,
        }),
        Ok(LlmResponse::Completion {
            content: "NEED: Port definition".into(),
            finish_reason: Some("stop".into()),
            elapsed_secs: 0.1,
        }),
        Ok(LlmResponse::Completion {
            content: "pub fn widget_b() -> i32 { 2 }".into(),
            finish_reason: Some("stop".into()),
            elapsed_secs: 0.1,
        }),
        Ok(LlmResponse::Completion {
            content: "pub fn widget() -> i32 { 42 }".into(),
            finish_reason: Some("stop".into()),
            elapsed_secs: 0.1,
        }),
    ]);

    let cfg = DesignForgeConfig::default();
    assert!(register_design_forge_with(cfg.clone(), fs.clone(), llm.clone()).is_ok());
    let svc = DesignForgeService::new(cfg, fs.clone(), llm);

    let store = svc.load_store(Path::new("/design")).unwrap();
    assert_eq!(store.cards.len(), 2);
    let packet = svc.assemble(Path::new("/design"), "widget").unwrap();
    assert!(packet.contains("widget"));

    let gen = svc
        .generate(
            Path::new("/design"),
            Path::new("/out"),
            &["widget".into(), "widget_b".into()],
        )
        .unwrap();
    assert_eq!(gen.items.len(), 2);
    assert!(gen.items[0].wrote);
    assert!(gen.items[1].wrote);

    fs.seed("/err.txt", "error[E0308]: mismatched types");
    let rep = svc
        .repair(
            Path::new("/design"),
            Path::new("/out"),
            "widget",
            Path::new("/err.txt"),
        )
        .unwrap();
    assert!(rep.lines >= 1);
    assert!(fs.get("/out/src/widget.rs").unwrap().contains("42"));
    assert!(svc
        .generate(Path::new("/design"), Path::new("/out"), &["missing".into()])
        .is_err());
}
