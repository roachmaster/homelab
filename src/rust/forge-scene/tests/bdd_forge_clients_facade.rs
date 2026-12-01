//! Layer 3 voice-checked BDD scenarios for `forge-clients` Phase 3A:
//! 1. Service receives `FacadeProvider` backed by `MemoryProcessClient`, acquires
//!    `GitOps`, resolves a revision, and asserts studio git policy on the recorded
//!    wire request without knowing the core type.
//! 2. Service receives `FacadeProvider` backed by `SpyIoClient` wrapping
//!    `MemoryProcessClient`, executes a fluent `ProcessCall`, and asserts `SpyRecorder`
//!    captured request + exit status while service saw the unchanged response.
//! 3. Service declares `requires: &[FACADE_BINDING, GIT_BINDING]` while
//!    `FacadeConfig` omits `git`, and `Registry::freeze()` fails with
//!    `ValidationError::MissingRequirement`.

use forge_clients::boot::{
    register, CoreMode, FacadeConfig, FacadeProvider, GitConfig, FACADE_BINDING, FS_BINDING,
    GIT_BINDING, PROCESS_BINDING, PROCESS_STREAMING_BINDING,
};
use forge_clients::fs::{FsRequest, FsSpyRecorder, MemoryFsClient};
use forge_clients::git::{GitOps, GitPolicy};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{
    EnvPolicy, ExitStatus, MemoryProcessSession, ProcessResponse, ProcessSpyRecorder,
    SessionSpyRecorder, StdinPolicy, StreamEvent, StreamKind, StreamSpawnRequest, TimeoutPolicy,
};
use forge_core::bootstrap::{PreparedGroup, Registry, ValidationError};
use forge_core::provider::Factory;
use forge_scene::bdd::{check_voice, ensure, parse, verify, Steps};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

const FEATURE: &str = include_str!("../features/forge_clients_facade.feature");

struct DownstreamRevisionService {
    facade: FacadeProvider,
}

impl DownstreamRevisionService {
    fn resolve_head(&self, repo: &Path) -> Result<String, String> {
        let git: &dyn GitOps = self.facade.git().map_err(|e| e.to_string())?;
        let raw = git
            .repo(repo)
            .timeout(Duration::from_secs(15))
            .run_bytes(&["rev-parse", "HEAD"])
            .map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&raw).trim().to_string())
    }

    fn run_echo(&self) -> Result<ProcessResponse, String> {
        let mut overrides = BTreeMap::new();
        overrides.insert("FORGE_TRACE".into(), "1".into());
        self.facade
            .process_call("/bin/echo")
            .map_err(|e| e.to_string())?
            .arg("facade-spy")
            .env(EnvPolicy::Cleared {
                retain: vec!["PATH".into()],
                set: overrides,
            })
            .stdin(StdinPolicy::Null)
            .bounded_timeout(Duration::from_secs(5))
            .execute()
            .map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct World {
    git_double: Option<MemoryProcessClient>,
    proc_spy: Option<ProcessSpyRecorder>,
    session_spy: Option<SessionSpyRecorder>,
    fs_spy: Option<FsSpyRecorder>,
    service: Option<DownstreamRevisionService>,
    resolved_revision: Option<String>,
    process_response: Option<ProcessResponse>,
    streamed_stdout: Option<Vec<u8>>,
    streamed_status: Option<ExitStatus>,
    fs_contents: Option<Vec<u8>>,
    omitted_git_config: Option<FacadeConfig>,
    freeze_validation_error: Option<ValidationError>,
}

#[test]
fn forge_clients_facade_feature() {
    let parsed = parse(FEATURE).expect("feature file parses cleanly");
    let voice_violations = check_voice(&parsed);
    assert!(
        voice_violations.is_empty(),
        "voice lint failed: {voice_violations:?}"
    );

    let steps = Steps::<World>::new()
        .given(
            "composition can wire a facade provider backed by a memory process double",
            |w, _| {
                let double = MemoryProcessClient::new();
                double.push_exit(0, b"deadbeef1234\n", b"");

                let facade_group = register(FacadeConfig::empty().with_git(GitConfig::memory(
                    double.clone(),
                    GitPolicy::default().with_no_optional_locks(true),
                )))
                .map_err(|e| e.to_string())?;
                let consumer_group = PreparedGroup::new(
                    "bdd.revision_service",
                    &["bdd.revision_service.api"],
                    &[FACADE_BINDING, GIT_BINDING],
                    (),
                )
                .map_err(|e| format!("consumer prepare failed: {e}"))?;

                let frozen = Registry::new()
                    .register(facade_group)
                    .map_err(|e| format!("facade register failed: {:?}", e.reason()))?
                    .register(consumer_group)
                    .map_err(|e| format!("consumer register failed: {:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("freeze failed: {:?}", e.reason()))?;
                let (((), facade_factory), ()) = frozen.into_factories();
                let facade = facade_factory
                    .create()
                    .map_err(|e| format!("facade create failed: {e}"))?;

                w.git_double = Some(double);
                w.service = Some(DownstreamRevisionService { facade });
                Ok(())
            },
        )
        .given(
            "composition can attach a spy core around a memory process double",
            |w, _| {
                let double = MemoryProcessClient::new();
                double.push_exit(0, b"facade-spy\n", b"");
                let recorder = ProcessSpyRecorder::new();

                let facade_group = register(FacadeConfig::empty().with_process(
                    CoreMode::spy_memory(double, recorder.clone()),
                ))
                .map_err(|e| e.to_string())?;
                let consumer_group = PreparedGroup::new(
                    "bdd.process_service",
                    &["bdd.process_service.api"],
                    &[FACADE_BINDING, PROCESS_BINDING],
                    (),
                )
                .map_err(|e| format!("consumer prepare failed: {e}"))?;

                let frozen = Registry::new()
                    .register(facade_group)
                    .map_err(|e| format!("facade register failed: {:?}", e.reason()))?
                    .register(consumer_group)
                    .map_err(|e| format!("consumer register failed: {:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("freeze failed: {:?}", e.reason()))?;
                let (((), facade_factory), ()) = frozen.into_factories();
                let facade = facade_factory
                    .create()
                    .map_err(|e| format!("facade create failed: {e}"))?;

                w.proc_spy = Some(recorder);
                w.service = Some(DownstreamRevisionService { facade });
                Ok(())
            },
        )
        .given(
            "composition needs to stage a facade configuration that omits the git client",
            |w, _| {
                w.omitted_git_config = Some(FacadeConfig::empty().with_process(
                    CoreMode::memory(MemoryProcessClient::new()),
                ));
                Ok(())
            },
        )
        .given(
            "composition can attach a spy core around a memory filesystem double",
            |w, _| {
                let mem = MemoryFsClient::new();
                mem.seed_file("/etc/forge/policy.yaml", b"mode: safe\n");
                let recorder = FsSpyRecorder::new();

                let facade_group = register(
                    FacadeConfig::empty().with_fs(CoreMode::spy_memory(mem, recorder.clone())),
                )
                .map_err(|e| e.to_string())?;
                let consumer_group = PreparedGroup::new(
                    "bdd.fs_service",
                    &["bdd.fs_service.api"],
                    &[FACADE_BINDING, FS_BINDING],
                    (),
                )
                .map_err(|e| format!("consumer prepare failed: {e}"))?;

                let frozen = Registry::new()
                    .register(facade_group)
                    .map_err(|e| format!("facade register failed: {:?}", e.reason()))?
                    .register(consumer_group)
                    .map_err(|e| format!("consumer register failed: {:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("freeze failed: {:?}", e.reason()))?;
                let (((), facade_factory), ()) = frozen.into_factories();
                let facade = facade_factory
                    .create()
                    .map_err(|e| format!("facade create failed: {e}"))?;

                w.fs_spy = Some(recorder);
                w.service = Some(DownstreamRevisionService { facade });
                Ok(())
            },
        )
        .given(
            "composition can attach a spy core around a memory streaming process double",
            |w, _| {
                let double = MemoryProcessSession::new();
                double.push_session(
                    vec![
                        (StreamKind::Stdout, StreamEvent::Chunk(b"stream-ok\n".to_vec())),
                        (StreamKind::Stdout, StreamEvent::Eof),
                    ],
                    ExitStatus::Exited(0),
                );
                let recorder = SessionSpyRecorder::new();

                let facade_group = register(FacadeConfig::empty().with_process_session(
                    CoreMode::spy_memory(double, recorder.clone()),
                ))
                .map_err(|e| e.to_string())?;
                let consumer_group = PreparedGroup::new(
                    "bdd.streaming_service",
                    &["bdd.streaming_service.api"],
                    &[FACADE_BINDING, PROCESS_STREAMING_BINDING],
                    (),
                )
                .map_err(|e| format!("consumer prepare failed: {e}"))?;

                let frozen = Registry::new()
                    .register(facade_group)
                    .map_err(|e| format!("facade register failed: {:?}", e.reason()))?
                    .register(consumer_group)
                    .map_err(|e| format!("consumer register failed: {:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("freeze failed: {:?}", e.reason()))?;
                let (((), facade_factory), ()) = frozen.into_factories();
                let facade = facade_factory
                    .create()
                    .map_err(|e| format!("facade create failed: {e}"))?;

                w.session_spy = Some(recorder);
                w.service = Some(DownstreamRevisionService { facade });
                Ok(())
            },
        )
        .when(
            "a downstream service acquires the git client to resolve a repository revision",
            |w, _| {
                let svc = w.service.as_ref().ok_or("service not wired")?;
                w.resolved_revision = Some(svc.resolve_head(Path::new("/repo"))?);
                Ok(())
            },
        )
        .when("the downstream service executes a fluent process call", |w, _| {
            let svc = w.service.as_ref().ok_or("service not wired")?;
            w.process_response = Some(svc.run_echo()?);
            Ok(())
        })
        .when(
            "a service requiring the git binding registers and freezes the startup registry",
            |w, _| {
                let cfg = w
                    .omitted_git_config
                    .take()
                    .ok_or("omitted git config missing")?;
                let facade_group = register(cfg).map_err(|e| e.to_string())?;
                let consumer_group = PreparedGroup::new(
                    "bdd.git_consumer",
                    &["bdd.git_consumer.api"],
                    &[FACADE_BINDING, GIT_BINDING],
                    (),
                )
                .map_err(|e| format!("consumer prepare failed: {e}"))?;

                let err = Registry::new()
                    .register(facade_group)
                    .map_err(|e| format!("facade register failed: {:?}", e.reason()))?
                    .register(consumer_group)
                    .map_err(|e| format!("consumer register failed: {:?}", e.reason()))?
                    .freeze()
                    .expect_err("freeze must reject missing GIT_BINDING");
                w.freeze_validation_error = Some(err.reason().clone());
                Ok(())
            },
        )
        .when(
            "the downstream service reads and writes a configuration file through the facade filesystem client",
            |w, _| {
                let svc = w.service.as_ref().ok_or("service not wired")?;
                let fs = svc.facade.fs().map_err(|e| e.to_string())?;
                let mut contents = fs
                    .read_bytes("/etc/forge/policy.yaml".into())
                    .map_err(|e| e.to_string())?;
                contents.extend_from_slice(b"updated: true\n");
                fs.write_bytes("/etc/forge/policy.yaml".into(), contents)
                    .map_err(|e| e.to_string())?;
                w.fs_contents = Some(
                    fs.read_bytes("/etc/forge/policy.yaml".into())
                        .map_err(|e| e.to_string())?,
                );
                Ok(())
            },
        )
        .when(
            "the downstream service spawns a streaming step and exchanges standard streams",
            |w, _| {
                let svc = w.service.as_ref().ok_or("service not wired")?;
                let mut handle = svc
                    .facade
                    .process_session()
                    .map_err(|e| e.to_string())?
                    .spawn(StreamSpawnRequest {
                        argv: vec!["run-step".into()],
                        cwd: None,
                        env: EnvPolicy::Inherit,
                        piped_stdin: true,
                        credentials: None,
                    })
                    .map_err(|e| e.to_string())?;
                handle.write_stdin(b"hello\n").map_err(|e| e.to_string())?;
                handle.close_stdin();
                let mut out = Vec::new();
                while let Some((_, ev)) = handle.recv_timeout(Duration::from_millis(10)) {
                    if let StreamEvent::Chunk(bytes) = ev {
                        out.extend_from_slice(&bytes);
                    }
                }
                let status = handle
                    .wait_timeout(Duration::from_millis(10))
                    .map_err(|e| e.to_string())?;
                w.streamed_stdout = Some(out);
                w.streamed_status = Some(status);
                Ok(())
            },
        )
        .then("the service sees the expected revision output", |w, _| {
            ensure(
                w.resolved_revision.as_deref() == Some("deadbeef1234"),
                format!("unexpected resolved revision: {:?}", w.resolved_revision),
            )
        })
        .then(
            "the recorded request pins hardened git hygiene without leaking the core type",
            |w, _| {
                let double = w.git_double.as_ref().ok_or("git double missing")?;
                let recorded = double.recorded_requests();
                ensure(
                    recorded.len() == 1,
                    format!("expected 1 recorded request, got {}", recorded.len()),
                )?;
                let req = &recorded[0];
                ensure(
                    req.argv
                        == vec![
                            "/usr/bin/git",
                            "--no-optional-locks",
                            "-C",
                            "/repo",
                            "rev-parse",
                            "HEAD",
                        ],
                    format!("unexpected argv: {:?}", req.argv),
                )?;
                ensure(
                    req.timeout == TimeoutPolicy::Bounded(Duration::from_secs(15)),
                    format!("unexpected timeout: {:?}", req.timeout),
                )?;
                match &req.env {
                    EnvPolicy::Cleared { retain, set } => ensure(
                        retain.is_empty()
                            && set.get("PATH").map(String::as_str) == Some("/usr/bin")
                            && set.get("GIT_CONFIG_GLOBAL").map(String::as_str)
                                == Some("/dev/null")
                            && set.get("GIT_CONFIG_NOSYSTEM").map(String::as_str) == Some("1")
                            && set.get("GIT_TERMINAL_PROMPT").map(String::as_str) == Some("0"),
                        format!("unexpected git env: {set:?}"),
                    ),
                    other => Err(format!("expected EnvPolicy::Cleared, got {other:?}")),
                }
            },
        )
        .then(
            "the service observes the unchanged exit code and stdout",
            |w, _| {
                let resp = w
                    .process_response
                    .as_ref()
                    .ok_or("missing process response")?;
                ensure(
                    resp.status == ExitStatus::Exited(0) && resp.stdout == b"facade-spy\n",
                    format!("unexpected response: {resp:?}"),
                )
            },
        )
        .then(
            "the spy recorder preserves sequence number, request payload, and completion status",
            |w, _| {
                let recorder = w.proc_spy.as_ref().ok_or("spy recorder missing")?;
                let entries = recorder.entries();
                ensure(
                    entries.len() == 1,
                    format!("expected 1 spy entry, got {}", entries.len()),
                )?;
                let entry = &entries[0];
                ensure(
                    entry.seq == 1
                        && entry.request.argv == vec!["/bin/echo", "facade-spy"]
                        && matches!(
                            &entry.outcome,
                            Ok(ProcessResponse {
                                status: ExitStatus::Exited(0),
                                stdout,
                                ..
                            }) if stdout == b"facade-spy\n"
                        ),
                    format!("unexpected spy entry: {entry:?}"),
                )
            },
        )
        .then(
            "registration freeze rejects the graph before runtime creation with a missing requirement error",
            |w, _| {
                ensure(
                    matches!(
                        &w.freeze_validation_error,
                        Some(ValidationError::MissingRequirement { group, binding })
                            if group == "bdd.git_consumer" && binding == GIT_BINDING
                    ),
                    format!(
                        "expected MissingRequirement on {GIT_BINDING}, got {:?}",
                        w.freeze_validation_error
                    ),
                )
            },
        )
        .then(
            "the downstream service sees the updated file contents in memory",
            |w, _| {
                ensure(
                    w.fs_contents.as_deref() == Some(b"mode: safe\nupdated: true\n"),
                    format!("unexpected fs contents: {:?}", w.fs_contents),
                )
            },
        )
        .then(
            "the filesystem spy recorder preserves the recorded read and write entries",
            |w, _| {
                let recorder = w.fs_spy.as_ref().ok_or("fs spy missing")?;
                let entries = recorder.entries();
                ensure(
                    entries.len() == 3
                        && matches!(entries[0].request, FsRequest::ReadBytes(_))
                        && matches!(entries[1].request, FsRequest::WriteBytes { .. })
                        && matches!(entries[2].request, FsRequest::ReadBytes(_)),
                    format!("unexpected fs spy entries: {entries:?}"),
                )
            },
        )
        .then(
            "the downstream service receives the streamed stdout chunk and exit status",
            |w, _| {
                ensure(
                    w.streamed_stdout.as_deref() == Some(b"stream-ok\n")
                        && w.streamed_status == Some(ExitStatus::Exited(0)),
                    format!(
                        "unexpected streamed outcome: {:?} {:?}",
                        w.streamed_stdout, w.streamed_status
                    ),
                )
            },
        )
        .then(
            "the session spy recorder captures the streaming spawn call",
            |w, _| {
                let recorder = w.session_spy.as_ref().ok_or("session spy missing")?;
                let entries = recorder.entries();
                ensure(
                    entries.len() == 1
                        && entries[0].seq == 1
                        && entries[0].request.argv == vec!["run-step"]
                        && entries[0].outcome.is_ok(),
                    format!("unexpected session spy entries: {entries:?}"),
                )
            },
        );

    verify(FEATURE, &steps).expect("forge_clients_facade.feature passes");
}
