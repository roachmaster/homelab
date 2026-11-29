//! Independent consumer tests for `forge-design-forge` over in-memory `IoClient` doubles.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider};
use forge_design_forge::{
    register_design_forge_with, DesignForgeConfig, DesignForgeError, FsError, FsRequest,
    FsResponse, LlmError, LlmRequest, LlmResponse,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<PathBuf, String>>>,
    calls: Arc<Mutex<usize>>,
}

impl MemFs {
    fn insert(&self, path: impl Into<PathBuf>, content: impl Into<String>) {
        self.files
            .lock()
            .unwrap()
            .insert(path.into(), content.into());
    }

    fn get(&self, path: impl AsRef<Path>) -> Option<String> {
        self.files.lock().unwrap().get(path.as_ref()).cloned()
    }

    fn call_count(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

impl IoClient for MemFs {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        *self.calls.lock().unwrap() += 1;
        match request {
            FsRequest::ListDir(dir) => {
                let files = self.files.lock().unwrap();
                let mut entries: Vec<String> = files
                    .keys()
                    .filter_map(|p| {
                        if p.parent() == Some(dir.as_path()) {
                            p.file_name().and_then(|n| n.to_str()).map(String::from)
                        } else {
                            None
                        }
                    })
                    .collect();
                entries.sort();
                Ok(FsResponse::Entries(entries))
            }
            FsRequest::ReadText(path) => self
                .files
                .lock()
                .unwrap()
                .get(&path)
                .cloned()
                .map(FsResponse::Text)
                .ok_or_else(|| FsError(format!("missing {}", path.display()))),
            FsRequest::WriteText { path, content } => {
                self.files.lock().unwrap().insert(path, content);
                Ok(FsResponse::Unit)
            }
            FsRequest::AppendText { path, content } => {
                let mut map = self.files.lock().unwrap();
                map.entry(path).or_default().push_str(&content);
                Ok(FsResponse::Unit)
            }
            FsRequest::CreateDirAll(_) => Ok(FsResponse::Unit),
            FsRequest::Exists(path) => Ok(FsResponse::Bool(
                self.files.lock().unwrap().contains_key(&path),
            )),
        }
    }
}

#[derive(Clone, Default)]
struct ScriptedLlm {
    replies: Arc<Mutex<VecDeque<Result<LlmResponse, LlmError>>>>,
    requests: Arc<Mutex<Vec<LlmRequest>>>,
}

impl ScriptedLlm {
    fn push(&self, reply: Result<LlmResponse, LlmError>) {
        self.replies.lock().unwrap().push_back(reply);
    }

    fn recorded(&self) -> Vec<LlmRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl IoClient for ScriptedLlm {
    type Request = LlmRequest;
    type Response = LlmResponse;
    type Error = LlmError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.requests.lock().unwrap().push(request);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(LlmError::Transport("no scripted reply".into())))
    }
}

fn seed_store(fs: &MemFs) {
    fs.insert("/design/rules.json", r#"{"rules":["No unsafe code."]}"#);
    fs.insert(
        "/design/glossary.json",
        r#"{"Animal":"A named creature","Unused":"Not included"}"#,
    );
    fs.insert(
        "/design/animal.json",
        r#"{
            "id":"animal","kind":"trait","file":"animal.rs",
            "summary":"Shared animal interface",
            "responsibilities":["Expose name"],
            "signature":"pub trait Animal { fn name(&self) -> &str; }"
        }"#,
    );
    fs.insert(
        "/design/dog.json",
        r#"{
            "id":"dog","kind":"struct","file":"dog.rs",
            "summary":"A loyal dog",
            "responsibilities":["Implement Animal"],
            "invariants":["Name is non-empty"],
            "glossary":["Animal"],
            "collaborators":["animal","missing_card"],
            "signature":"pub struct Dog(String);"
        }"#,
    );
}

#[test]
fn registrar_validates_freezes_rejects_duplicates_and_avoids_io() {
    let fs = MemFs::default();
    let llm = ScriptedLlm::default();

    let bad = DesignForgeConfig {
        api_url: "ftp://invalid".into(),
        ..DesignForgeConfig::default()
    };
    assert!(matches!(
        register_design_forge_with(bad, fs.clone(), llm.clone()),
        Err(DesignForgeError::Config(_))
    ));
    assert_eq!(fs.call_count(), 0);
    assert!(llm.recorded().is_empty());

    let group1 =
        register_design_forge_with(DesignForgeConfig::default(), fs.clone(), llm.clone()).unwrap();
    let group2 =
        register_design_forge_with(DesignForgeConfig::default(), fs.clone(), llm.clone()).unwrap();
    let reg = Registry::new().register(group1).unwrap();
    let dup = reg
        .register(group2)
        .expect_err("duplicate binding rejected");
    let frozen = dup.into_parts().0.freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    assert_eq!(fs.call_count(), 0);

    let singleton = factories.service.clone().into_singleton().unwrap();
    let transient = factories.service.into_transient();
    let _s1 = singleton.acquire().unwrap();
    let _t1 = transient.acquire().unwrap();
}

#[test]
fn generate_handles_need_round_and_hallucination_clear_retry() {
    let fs = MemFs::default();
    seed_store(&fs);
    let llm = ScriptedLlm::default();
    // 1st attempt: NEED-only
    llm.push(Ok(LlmResponse::Completion {
        content: "NEED: animal trait".into(),
        finish_reason: Some("stop".into()),
        elapsed_secs: 1.2,
    }));
    // 2nd attempt (after store answer): invented module -> triggers erase + retry
    llm.push(Ok(LlmResponse::Completion {
        content: "use crate::ghost::Ghost;\npub struct Dog(String);".into(),
        finish_reason: Some("stop".into()),
        elapsed_secs: 2.0,
    }));
    llm.push(Ok(LlmResponse::SlotErased {
        http_status: Some(200),
        body: "ok".into(),
    }));
    // 3rd attempt (retry): valid fenced Rust
    llm.push(Ok(LlmResponse::Completion {
        content: "```rust\nuse crate::animal::Animal;\npub struct Dog(String);\n```".into(),
        finish_reason: Some("stop".into()),
        elapsed_secs: 1.5,
    }));

    let frozen = Registry::new()
        .register(
            register_design_forge_with(DesignForgeConfig::default(), fs.clone(), llm.clone())
                .unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();
    let service = factories.service.create().unwrap();

    let report = service
        .generate(Path::new("/design"), Path::new("/out"), &["dog".into()])
        .unwrap();
    assert_eq!(report.items.len(), 1);
    assert!(report.items[0].wrote);
    assert!(report.items[0].note.contains("round1 NEED x1"));
    assert_eq!(
        fs.get("/out/src/dog.rs").as_deref(),
        Some("use crate::animal::Animal;\npub struct Dog(String);\n")
    );
    let log = fs.get("/out/llm-log.jsonl").unwrap();
    assert!(log.contains("\"outcome\":\"invented\""));
    assert!(log.contains("\"outcome\":\"memory_cleared\""));
    assert!(log.contains("\"slot_erase_ok\":true"));
}
