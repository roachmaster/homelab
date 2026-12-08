use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{
    feature_args, register_repo_tools_with, CargoHelperOptions, QaDriverOutcome, QaDriverRequest,
    QaRunOutcome, RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse, RepoToolError,
    RepoToolsConfig,
};
use forge_scene::bdd::{verify, Steps};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const FEATURE: &str = include_str!("../features/forge_repo_ui_qa.feature");

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    exes: Arc<Mutex<BTreeSet<String>>>,
    seq: Arc<AtomicUsize>,
    mutate_on_second_read: Arc<AtomicUsize>,
}

impl MemFs {
    fn put(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.into(), bytes.into());
    }

    fn add_exe(&self, name: &str) {
        self.exes.lock().unwrap().insert(name.to_string());
    }
}

impl IoClient for MemFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            RepoFsRequest::ReadBytes(p) => {
                let mut map = self.files.lock().unwrap();
                if p == Path::new("/repo/src/a.rs")
                    && self.mutate_on_second_read.load(Ordering::Relaxed) > 0
                {
                    let n = self.mutate_on_second_read.fetch_add(1, Ordering::Relaxed);
                    if n >= 2 {
                        map.insert(p.clone(), b"mutated!".to_vec());
                    }
                }
                map.get(&p)
                    .cloned()
                    .map(RepoFsResponse::Bytes)
                    .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display())))
            }
            RepoFsRequest::WriteBytes { path, bytes } => {
                self.files.lock().unwrap().insert(path, bytes);
                Ok(RepoFsResponse::Unit)
            }
            RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(
                self.files.lock().unwrap().contains_key(&p),
            )),
            RepoFsRequest::IsDir(p) => Ok(RepoFsResponse::Bool(
                self.files
                    .lock()
                    .unwrap()
                    .keys()
                    .any(|k| k.starts_with(&p) && k != &p),
            )),
            RepoFsRequest::IsSymlink(_) => Ok(RepoFsResponse::Bool(false)),
            RepoFsRequest::ReadLink(p) => {
                Err(RepoToolError::Io(format!("not symlink {}", p.display())))
            }
            RepoFsRequest::FileLen(p) => Ok(RepoFsResponse::Len(
                self.files
                    .lock()
                    .unwrap()
                    .get(&p)
                    .map(|b| b.len() as u64)
                    .unwrap_or(0),
            )),
            RepoFsRequest::ListDir(_) => Ok(RepoFsResponse::Entries(Vec::new())),
            RepoFsRequest::WalkFiles { root, .. } => Ok(RepoFsResponse::Paths(
                self.files
                    .lock()
                    .unwrap()
                    .keys()
                    .filter(|k| k.starts_with(&root))
                    .cloned()
                    .collect(),
            )),
            RepoFsRequest::CreateTempDir { parent, prefix } => {
                let id = self.seq.fetch_add(1, Ordering::Relaxed);
                Ok(RepoFsResponse::Path(parent.join(format!("{prefix}{id}"))))
            }
            RepoFsRequest::CopyTreeFollowRoot { .. } => Ok(RepoFsResponse::Unit),
            RepoFsRequest::FindExecutable(name) => {
                let found = self
                    .exes
                    .lock()
                    .unwrap()
                    .contains(&name)
                    .then(|| PathBuf::from(format!("/usr/bin/{name}")));
                Ok(RepoFsResponse::OptPath(found))
            }
        }
    }
}

type ProcCalls = Arc<Mutex<Vec<(String, Vec<String>)>>>;

#[derive(Clone, Default)]
struct ScriptedProc {
    fs: MemFs,
    calls: ProcCalls,
    non_reproducible_assets: bool,
    asset_build_count: Arc<AtomicUsize>,
}

impl IoClient for ScriptedProc {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls
            .lock()
            .unwrap()
            .push((request.program.clone(), request.args.clone()));

        if request.program == "git" {
            let sub = request.args.first().map(String::as_str).unwrap_or("");
            if sub == "rev-parse" {
                return Ok(RepoProcResponse {
                    exit_code: 0,
                    stdout: format!("{}\n", "a".repeat(40)).into_bytes(),
                    stderr: Vec::new(),
                });
            }
            if sub == "status" {
                return Ok(RepoProcResponse {
                    exit_code: 0,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                });
            }
            if sub == "ls-files" {
                return Ok(RepoProcResponse {
                    exit_code: 0,
                    stdout: b"src/a.rs\0".to_vec(),
                    stderr: Vec::new(),
                });
            }
        }

        if request.program == "cargo" {
            if request.args.first().map(String::as_str) == Some("metadata") {
                let meta = json!({"target_directory": "/repo/src/rust/target"}).to_string();
                return Ok(RepoProcResponse {
                    exit_code: 0,
                    stdout: meta.into_bytes(),
                    stderr: Vec::new(),
                });
            }
            if let Some(pos) = request.args.iter().position(|a| a == "--output") {
                if let Some(out_dir) = request.args.get(pos + 1) {
                    let n = self.asset_build_count.fetch_add(1, Ordering::Relaxed);
                    let payload = if self.non_reproducible_assets {
                        format!("console.log({n});")
                    } else {
                        "console.log(0);".to_string()
                    };
                    self.fs.put(Path::new(out_dir).join("main.js"), payload);
                    self.fs.put(
                        Path::new(out_dir).join("worker.js"),
                        "self.onmessage=()=>{};",
                    );
                }
            }
        }

        Ok(RepoProcResponse {
            exit_code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
}

#[derive(Clone)]
struct FakeDriver {
    fs: MemFs,
    outcome: QaDriverOutcome,
}

impl IoClient for FakeDriver {
    type Request = QaDriverRequest;
    type Response = QaDriverOutcome;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if self.outcome == QaDriverOutcome::Passed {
            self.fs.put(
                request.browser_output.join("result.json"),
                r#"{"status":"passed"}"#,
            );
        }
        Ok(self.outcome)
    }
}

#[derive(Default)]
struct World {
    fs: MemFs,
    proc: ScriptedProc,
    driver_outcome: Option<QaDriverOutcome>,
    feature_err: bool,
    ui_check_err: Option<String>,
    qa_outcome: Option<QaRunOutcome>,
}

fn setup_qa_world(w: &mut World, outcome: QaDriverOutcome, mutate_mid_run: bool) {
    w.fs = MemFs::default();
    w.fs.add_exe("cargo");
    w.fs.add_exe("node");
    w.fs.add_exe("git");
    w.fs.put(
        "/repo/src/rust/applications/forge-portal-web/tests/browser/node_modules/@playwright/test/package.json",
        "{}",
    );
    w.fs.put("/repo/src/a.rs", "fn main() {}");
    if mutate_mid_run {
        w.fs.mutate_on_second_read.store(1, Ordering::Relaxed);
    }
    w.proc = ScriptedProc {
        fs: w.fs.clone(),
        calls: Arc::new(Mutex::new(Vec::new())),
        non_reproducible_assets: false,
        asset_build_count: Arc::new(AtomicUsize::new(0)),
    };
    w.driver_outcome = Some(outcome);
}

fn run_qa_in_world(w: &mut World) -> Result<(), String> {
    let group = register_repo_tools_with(
        RepoToolsConfig::for_repo_root("/repo"),
        w.fs.clone(),
        w.proc.clone(),
    )
    .map_err(|e| e.to_string())?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?;
    let ((), factories) = frozen.into_factories();
    let provider = factories
        .service
        .into_singleton()
        .map_err(|e| e.to_string())?;
    let svc = provider.acquire().map_err(|e| e.to_string())?;
    let driver = FakeDriver {
        fs: w.fs.clone(),
        outcome: w.driver_outcome.unwrap_or(QaDriverOutcome::Passed),
    };
    let out = svc
        .run_ui_qa(&driver, Path::new("/tmp/qa-out"))
        .map_err(|e| e.to_string())?;
    w.qa_outcome = Some(out);
    Ok(())
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given(
            "a caller can invoke cargo helpers through an in-memory process executor",
            |w, _| {
                w.fs = MemFs::default();
                w.proc = ScriptedProc {
                    fs: w.fs.clone(),
                    calls: Arc::new(Mutex::new(Vec::new())),
                    non_reproducible_assets: false,
                    asset_build_count: Arc::new(AtomicUsize::new(0)),
                };
                Ok(())
            },
        )
        .when(
            "the caller runs the agent helper with quoted config arguments and checks exclusive features",
            |w, _| {
                let group = register_repo_tools_with(
                    RepoToolsConfig::for_repo_root("/repo"),
                    w.fs.clone(),
                    w.proc.clone(),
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
                svc.run_cargo_helper(
                    "agent",
                    &CargoHelperOptions {
                        args_raw: r#"--config "my agent.toml""#.into(),
                        ..CargoHelperOptions::default()
                    },
                )
                .map_err(|e| e.to_string())?;
                w.feature_err = feature_args(true, true, "").is_err();
                Ok(())
            },
        )
        .then(
            "the executor receives literal tokenized arguments and exclusive feature flags are rejected",
            |w, _| {
                let calls = w.proc.calls.lock().unwrap();
                let has_literal = calls.iter().any(|(prog, args)| {
                    prog == "cargo" && args.iter().any(|a| a == "my agent.toml")
                });
                if has_literal && w.feature_err {
                    Ok(())
                } else {
                    Err(format!("calls={calls:?}, feature_err={}", w.feature_err))
                }
            },
        )
        .given(
            "a caller can supply two UI asset builds whose output files differ in SHA-256",
            |w, _| {
                w.fs = MemFs::default();
                w.proc = ScriptedProc {
                    fs: w.fs.clone(),
                    calls: Arc::new(Mutex::new(Vec::new())),
                    non_reproducible_assets: true,
                    asset_build_count: Arc::new(AtomicUsize::new(0)),
                };
                Ok(())
            },
        )
        .when("the caller runs the UI asset reproducibility check", |w, _| {
            let group = register_repo_tools_with(
                RepoToolsConfig::for_repo_root("/repo"),
                w.fs.clone(),
                w.proc.clone(),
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
            w.ui_check_err = svc.check_ui_assets().err().map(|e| e.to_string());
            Ok(())
        })
        .then(
            "the check reports a reproducibility failure before running browser checks",
            |w, _| {
                let err = w.ui_check_err.as_deref().unwrap_or("");
                let node_ran = w
                    .proc
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(prog, _)| prog == "node");
                if err.contains("not reproducible") && !node_ran {
                    Ok(())
                } else {
                    Err(format!("err={err:?}, node_ran={node_ran}"))
                }
            },
        )
        .given(
            "a caller can supply all QA prerequisites, stable git fingerprints, and a passing browser driver",
            |w, _| {
                setup_qa_world(w, QaDriverOutcome::Passed, false);
                Ok(())
            },
        )
        .when("the caller executes the headless UI QA orchestration", |w, _| {
            run_qa_in_world(w)
        })
        .then(
            "the QA report marks all four stages passed with unchanged source consistency",
            |w, _| {
                let out = w.qa_outcome.as_ref().ok_or("missing qa outcome")?;
                let all_pass = out.report.stages.iter().all(|s| s.status == "passed");
                if out.exit_code == 0
                    && out.report.status == "passed"
                    && all_pass
                    && out.report.source_consistency.as_deref() == Some("unchanged")
                {
                    Ok(())
                } else {
                    Err(format!("unexpected qa report: {:?}", out.report))
                }
            },
        )
        .given(
            "a caller can supply a browser driver that exceeds its deadline after graceful cleanup",
            |w, _| {
                setup_qa_world(w, QaDriverOutcome::DriverDeadline, false);
                Ok(())
            },
        )
        .when(
            "the caller executes the headless UI QA orchestration under a deadline timeout",
            |w, _| run_qa_in_world(w),
        )
        .then(
            "the QA report fails at browser-journeys with the driver_deadline category",
            |w, _| {
                let out = w.qa_outcome.as_ref().ok_or("missing qa outcome")?;
                let stage = out.report.stages.last().ok_or("missing stage")?;
                if out.exit_code == 1
                    && stage.id == "browser-journeys"
                    && stage.status == "failed"
                    && stage.failure_category.as_deref() == Some("driver_deadline")
                {
                    Ok(())
                } else {
                    Err(format!("unexpected stage: {stage:?}"))
                }
            },
        )
        .given(
            "a caller can supply a repository whose file bytes change between QA start and completion",
            |w, _| {
                setup_qa_world(w, QaDriverOutcome::Passed, true);
                Ok(())
            },
        )
        .when(
            "the caller executes the headless UI QA orchestration against the mutating repository",
            |w, _| run_qa_in_world(w),
        )
        .then(
            "the QA report marks source consistency as changed and fails the run",
            |w, _| {
                let out = w.qa_outcome.as_ref().ok_or("missing qa outcome")?;
                if out.exit_code == 1
                    && out.report.status == "failed"
                    && out.report.source_consistency.as_deref() == Some("changed")
                {
                    Ok(())
                } else {
                    Err(format!("unexpected report: {:?}", out.report))
                }
            },
        )
}

#[test]
fn bdd_forge_repo_ui_qa() {
    let report = verify(FEATURE, &steps()).expect("forge_repo_ui_qa.feature must pass");
    assert_eq!(report.scenarios, 5);
}
