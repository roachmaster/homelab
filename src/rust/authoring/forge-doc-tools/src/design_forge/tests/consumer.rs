//! Independent consumer tests for `forge-design-forge` over in-memory `IoClient` doubles.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider};
use forge_doc_tools::design_forge::{
    register_design_forge_with, ChatMessage, DesignForgeConfig, DesignForgeError, FsError,
    FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse,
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

#[test]
fn timed_out_completion_retries_once_even_when_slot_erase_fails() {
    let fs = MemFs::default();
    let llm = ScriptedLlm::default();
    llm.push(Err(LlmError::Timeout { elapsed_secs: 3.5 }));
    llm.push(Err(LlmError::Transport("cache unavailable".into())));
    llm.push(Err(LlmError::Timeout { elapsed_secs: 4.0 }));
    let config = DesignForgeConfig::default();
    let frozen = Registry::new()
        .register(register_design_forge_with(config.clone(), fs.clone(), llm.clone()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();
    let service = factories.service.create().unwrap();
    let messages = [ChatMessage {
        role: "user".into(),
        content: "write a function".into(),
    }];
    let error = service
        .call_model_with_policy(Path::new("/out"), &messages, "generate", None, 32)
        .unwrap_err();
    assert_eq!(error, DesignForgeError::Timeout { elapsed_secs: 4.0 });

    let completion = LlmRequest::ChatCompletion {
        url: config.api_url,
        model: config.model,
        messages: messages.to_vec(),
        temperature: 0.2,
        max_tokens: 32,
        timeout_secs: config.abort_secs,
    };
    assert_eq!(
        llm.recorded(),
        [
            completion.clone(),
            LlmRequest::EraseSlot {
                slots_url: config.slots_url,
                timeout_secs: config.erase_timeout_secs,
            },
            completion,
        ]
    );
    let log = fs.get("/out/llm-log.jsonl").unwrap();
    let records: Vec<serde_json::Value> = log
        .lines()
        .map(|row| serde_json::from_str(row).unwrap())
        .collect();
    assert_eq!(records.len(), 3);
    assert_eq!(records[0]["outcome"], "timeout");
    assert_eq!(records[0]["elapsed_s"], 3.5);
    assert_eq!(records[1]["outcome"], "memory_cleared");
    assert_eq!(records[1]["slot_erase_ok"], false);
    assert_eq!(records[1]["body"], "LLM transport error: cache unavailable");
    assert_eq!(records[2]["outcome"], "timeout");
    assert_eq!(records[2]["label"], "generate:retry");
    assert_eq!(records[2]["elapsed_s"], 4.0);
}

#[test]
fn truncated_completion_reports_the_retry_protocol_error() {
    let fs = MemFs::default();
    let llm = ScriptedLlm::default();
    llm.push(Ok(LlmResponse::Completion {
        content: "pub fn partial".into(),
        finish_reason: Some("length".into()),
        elapsed_secs: 1.0,
    }));
    llm.push(Ok(LlmResponse::SlotErased {
        http_status: Some(200),
        body: "erased".into(),
    }));
    llm.push(Err(LlmError::Protocol("unexpected reply shape".into())));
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
    assert_eq!(
        service
            .call_model_with_policy(Path::new("/out"), &[], "generate", None, 32)
            .unwrap_err(),
        DesignForgeError::Transport("unexpected reply shape".into())
    );
    let requests = llm.recorded();
    assert!(matches!(
        requests.as_slice(),
        [
            LlmRequest::ChatCompletion { .. },
            LlmRequest::EraseSlot { .. },
            LlmRequest::ChatCompletion { .. }
        ]
    ));
    assert_eq!(requests[0], requests[2]);
    let log = fs.get("/out/llm-log.jsonl").unwrap();
    assert_eq!(log.lines().count(), 2);
    assert!(log.contains("\"outcome\":\"truncated\""));
    assert!(log.contains("\"slot_erase_ok\":true"));
}
