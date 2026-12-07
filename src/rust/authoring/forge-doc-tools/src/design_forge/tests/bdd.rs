//! `forge-scene` BDD bindings for `forge-design-forge`.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_doc_tools::design_forge::{
    register_design_forge_with, DesignForgeConfig, DesignForgeError, FsError, FsRequest,
    FsResponse, GenerationReport, LlmError, LlmRequest, LlmResponse, RepairReport,
};
use forge_scene::bdd::{ensure, verify, Steps};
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
    fn calls(&self) -> usize {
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
                let mut entries: Vec<String> = self
                    .files
                    .lock()
                    .unwrap()
                    .keys()
                    .filter_map(|p| {
                        (p.parent() == Some(dir.as_path()))
                            .then(|| p.file_name().and_then(|n| n.to_str()).map(String::from))
                            .flatten()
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
                self.files
                    .lock()
                    .unwrap()
                    .entry(path)
                    .or_default()
                    .push_str(&content);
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
struct FakeLlm {
    replies: Arc<Mutex<VecDeque<Result<LlmResponse, LlmError>>>>,
    requests: Arc<Mutex<Vec<LlmRequest>>>,
}

impl FakeLlm {
    fn push(&self, reply: Result<LlmResponse, LlmError>) {
        self.replies.lock().unwrap().push_back(reply);
    }
    fn requests(&self) -> Vec<LlmRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl IoClient for FakeLlm {
    type Request = LlmRequest;
    type Response = LlmResponse;
    type Error = LlmError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.requests.lock().unwrap().push(request);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(LlmError::Transport("empty script".into())))
    }
}

#[derive(Default)]
struct World {
    fs: MemFs,
    llm: FakeLlm,
    reg_err: Option<DesignForgeError>,
    packet: Option<String>,
    gen_report: Option<GenerationReport>,
    repair_report: Option<RepairReport>,
}

fn seed(fs: &MemFs) {
    fs.insert("/design/rules.json", r#"{"rules":["Keep it pure."]}"#);
    fs.insert("/design/glossary.json", r#"{"Animal":"Named entity"}"#);
    fs.insert(
        "/design/animal.json",
        r#"{"id":"animal","kind":"trait","file":"animal.rs","summary":"Base trait","responsibilities":["Name"],"signature":"pub trait Animal {}"}"#,
    );
    fs.insert(
        "/design/dog.json",
        r#"{"id":"dog","kind":"struct","file":"dog.rs","summary":"Dog","responsibilities":["Bark"],"glossary":["Animal"],"collaborators":["animal"],"signature":"pub struct Dog;"}"#,
    );
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given(
            "the design forge registrar can validate configuration before startup",
            |_, _| Ok(()),
        )
        .when("an invalid API URL is staged for registration", |w, _| {
            let cfg = DesignForgeConfig {
                api_url: "invalid://bad".into(),
                ..DesignForgeConfig::default()
            };
            w.reg_err = register_design_forge_with(cfg, w.fs.clone(), w.llm.clone()).err();
            Ok(())
        })
        .then("registration fails and zero ports are touched", |w, _| {
            ensure(w.reg_err.is_some(), "expected config error")?;
            ensure(w.fs.calls() == 0, "expected zero fs calls")?;
            ensure(w.llm.requests().is_empty(), "expected zero llm calls")
        })
        .given(
            "the design forge harness can read cards from a memory store",
            |w, _| {
                seed(&w.fs);
                Ok(())
            },
        )
        .when("a packet is assembled for the {} target", |w, args| {
            let frozen = Registry::new()
                .register(
                    register_design_forge_with(
                        DesignForgeConfig::default(),
                        w.fs.clone(),
                        w.llm.clone(),
                    )
                    .unwrap(),
                )
                .unwrap()
                .freeze()
                .unwrap();
            let ((), f) = frozen.into_factories();
            let svc = f.service.create().unwrap();
            w.packet = Some(svc.assemble(Path::new("/design"), &args[0]).unwrap());
            Ok(())
        })
        .then(
            "the packet lists house rules, glossary terms, and collaborator signatures",
            |w, _| {
                let p = w.packet.as_deref().unwrap_or("");
                ensure(p.contains("# House rules"), "missing house rules")?;
                ensure(p.contains("- Animal: Named entity"), "missing glossary")?;
                ensure(p.contains("## animal: Base trait"), "missing collaborator")
            },
        )
        .given(
            "the design forge harness can intercept invented crate imports",
            |w, _| {
                seed(&w.fs);
                Ok(())
            },
        )
        .when(
            "generation first returns an invented module and then valid code",
            |w, _| {
                w.llm.push(Ok(LlmResponse::Completion {
                    content: "use crate::imaginary::Thing;\npub struct Dog;".into(),
                    finish_reason: Some("stop".into()),
                    elapsed_secs: 1.0,
                }));
                w.llm.push(Ok(LlmResponse::SlotErased {
                    http_status: Some(200),
                    body: "ok".into(),
                }));
                w.llm.push(Ok(LlmResponse::Completion {
                    content: "use crate::animal::Animal;\npub struct Dog;".into(),
                    finish_reason: Some("stop".into()),
                    elapsed_secs: 1.0,
                }));
                let frozen = Registry::new()
                    .register(
                        register_design_forge_with(
                            DesignForgeConfig::default(),
                            w.fs.clone(),
                            w.llm.clone(),
                        )
                        .unwrap(),
                    )
                    .unwrap()
                    .freeze()
                    .unwrap();
                let ((), f) = frozen.into_factories();
                let svc = f.service.create().unwrap();
                w.gen_report = Some(
                    svc.generate(Path::new("/design"), Path::new("/out"), &["dog".into()])
                        .unwrap(),
                );
                Ok(())
            },
        )
        .then(
            "the slot is erased once and the retried source file is saved",
            |w, _| {
                let erases = w
                    .llm
                    .requests()
                    .iter()
                    .filter(|r| matches!(r, LlmRequest::EraseSlot { .. }))
                    .count();
                ensure(erases == 1, "expected 1 slot erase")?;
                ensure(
                    w.fs.get("/out/src/dog.rs").as_deref()
                        == Some("use crate::animal::Animal;\npub struct Dog;\n"),
                    "expected retried file written",
                )
            },
        )
        .given(
            "the design forge harness can stop retrying after one clear",
            |w, _| {
                seed(&w.fs);
                Ok(())
            },
        )
        .when("generation hits a timeout twice in a row", |w, _| {
            w.llm.push(Err(LlmError::Timeout {
                elapsed_secs: 120.0,
            }));
            w.llm.push(Ok(LlmResponse::SlotErased {
                http_status: Some(200),
                body: "ok".into(),
            }));
            w.llm.push(Err(LlmError::Timeout {
                elapsed_secs: 120.0,
            }));
            let frozen = Registry::new()
                .register(
                    register_design_forge_with(
                        DesignForgeConfig::default(),
                        w.fs.clone(),
                        w.llm.clone(),
                    )
                    .unwrap(),
                )
                .unwrap()
                .freeze()
                .unwrap();
            let ((), f) = frozen.into_factories();
            let svc = f.service.create().unwrap();
            w.gen_report = Some(
                svc.generate(Path::new("/design"), Path::new("/out"), &["dog".into()])
                    .unwrap(),
            );
            Ok(())
        })
        .then(
            "a blocked NEED marker is recorded and no source file is written",
            |w, _| {
                ensure(
                    w.fs.get("/out/NEED-dog.txt")
                        .as_deref()
                        .unwrap_or("")
                        .starts_with("blocked: timeout:"),
                    "expected NEED marker",
                )?;
                ensure(
                    w.fs.get("/out/src/dog.rs").is_none(),
                    "source must not exist",
                )
            },
        )
        .given(
            "the design forge harness can run a single lean repair round",
            |w, _| {
                seed(&w.fs);
                w.fs.insert("/out/src/dog.rs", "pub struct Dog(\n");
                w.fs.insert("/err.txt", "error: unexpected eof");
                Ok(())
            },
        )
        .when(
            "a broken target file is repaired with compiler diagnostics",
            |w, _| {
                w.llm.push(Ok(LlmResponse::Completion {
                    content: "pub struct Dog;".into(),
                    finish_reason: Some("stop".into()),
                    elapsed_secs: 1.1,
                }));
                let frozen = Registry::new()
                    .register(
                        register_design_forge_with(
                            DesignForgeConfig::default(),
                            w.fs.clone(),
                            w.llm.clone(),
                        )
                        .unwrap(),
                    )
                    .unwrap()
                    .freeze()
                    .unwrap();
                let ((), f) = frozen.into_factories();
                let svc = f.service.create().unwrap();
                w.repair_report = Some(
                    svc.repair(
                        Path::new("/design"),
                        Path::new("/out"),
                        "dog",
                        Path::new("/err.txt"),
                    )
                    .unwrap(),
                );
                Ok(())
            },
        )
        .then(
            "the repaired file is written with a lean packet and raised token cap",
            |w, _| {
                ensure(
                    w.fs.get("/out/src/dog.rs").as_deref() == Some("pub struct Dog;\n"),
                    "expected repaired file",
                )?;
                let reqs = w.llm.requests();
                match reqs.first() {
                    Some(LlmRequest::ChatCompletion {
                        messages,
                        max_tokens,
                        ..
                    }) => {
                        ensure(*max_tokens >= 2800, "repair cap must be >= 2800")?;
                        let user = &messages[1].content;
                        ensure(
                            !user.contains("# Collaborator interfaces"),
                            "repair packet must omit collaborators",
                        )
                    }
                    _ => Err("expected ChatCompletion request".into()),
                }
            },
        )
}

#[test]
fn bdd_forge_design_forge() {
    let report = verify(
        include_str!("../../../../../forge-scene/features/forge_design_forge.feature"),
        &steps(),
    )
    .expect("forge_design_forge.feature must pass");
    assert_eq!(report.scenarios, 5);
}
