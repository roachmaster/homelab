//! Layer 3 voice-checked BDD scenarios for `forge-ci-service`.

use forge_ci::service::boot::{register, RunningCiService, GROUP_ID, SERVICE_BINDING};
use forge_ci::service::bridge::{
    build_bridge, CiServicePayload, CiServiceResponse, SubmitArgs, VerifiedCallerContext,
    CONTRACT_VERSION, ROUTE_SUBMIT,
};
use forge_ci::service::config::ServiceConfig;
use forge_ci::service::ledger::{
    DurableLedger, EnqueueRequest, JenkinsShadowVerdict, RunRecord, RunStatus, ShadowComparison,
    Verdict,
};
use forge_ci::service::manifest::{build_manifest_contract, validate_manifest_hash};
use forge_ci::service::supervisor::SupervisorEngine;
use forge_ci_common::native_policy::NATIVE_PROFILE;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::{FsConfig, FsService, MemoryFsClient};
use forge_clients::process::{
    ExitStatus, MemoryProcessSession, ProcessSessionConfig, SessionSpyRecorder, StreamEvent,
    StreamKind,
};
use forge_core::bootstrap::Registry;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::provider::Factory;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::publication::jenkins_lifecycle::LifecycleTracker;
use forge_work::publication::publication_clients::{CommandExecutor, PublicationError};
use forge_work::publication::trusted_delivery::{
    CiServiceConfig, DeliveryConfig, ForgeJenkinsPort,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const FEATURE: &str =
    include_str!("../../../../../authoring/forge-scene/features/forge_ci_service.feature");
const ACTION_1: &str = "00000000-0000-4000-8000-000000000101";
const ACTION_2: &str = "00000000-0000-4000-8000-000000000102";
const ACTION_3: &str = "00000000-0000-4000-8000-000000000103";

#[derive(Default)]
struct CiServiceWorld {
    mem_fs: MemoryFsClient,
    mem_proc: MemoryProcessSession,
    spy_rec: SessionSpyRecorder,
    engine: Option<Arc<SupervisorEngine>>,
    state_dir: PathBuf,
    results_dir: PathBuf,
    expected_digest: String,
    literal_rejected: bool,
    run1: Option<RunRecord>,
    run2: Option<RunRecord>,
    recovered_ledger: Option<DurableLedger>,
    recovered_next: Option<RunRecord>,
    shadow_matched: Option<ShadowComparison>,
    shadow_diverged: Option<ShadowComparison>,
    pub_tmp: Option<PathBuf>,
    pub_service: Option<RunningCiService>,
    pub_delivery_cfg: Option<DeliveryConfig>,
    pub_run_number: Option<i64>,
    pub_observed: Option<(String, Value)>,
    pub_lifecycle_build: Option<i64>,
    pub_lifecycle_kinds: Vec<String>,
}

struct UnusedCommandExec;

impl CommandExecutor for UnusedCommandExec {
    fn execute(
        &mut self,
        _argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&std::path::Path>,
        _input: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> Result<Vec<u8>, PublicationError> {
        Err(PublicationError::new("legacy CLI must not be called"))
    }
}

fn start_live_loopback_fixture(
    tag: &str,
    write_receipt: bool,
) -> Result<(PathBuf, RunningCiService, DeliveryConfig), String> {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(format!("forge-ci-bdd-{tag}-{}", uuid::Uuid::new_v4()));
    let state_dir = base.join("state");
    let results_dir = base.join("results");
    let actions_dir = base.join("pub-state").join("actions");
    std::fs::create_dir_all(&state_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&results_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&actions_dir).map_err(|e| e.to_string())?;

    let token = "bdd-live-loopback-token-0123456789";
    let token_path = base.join("service.token");
    std::fs::write(&token_path, format!("{token}\n")).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| e.to_string())?;

    let script = base.join("check.sh");
    let body = if write_receipt {
        format!(
            "#!/bin/sh\nset -eu\ncat > \"{}/$1.json\" <<EOF\n{{\"action_id\":\"$1\",\"status\":\"passed\",\"cleanup_confirmed\":true,\"build_number\":$BUILD_NUMBER}}\nEOF\n",
            results_dir.display()
        )
    } else {
        "#!/bin/sh\nexit 0\n".to_string()
    };
    std::fs::write(&script, body).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| e.to_string())?;

    let mut cfg = ServiceConfig::default_for_state_dir(&state_dir, token);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.results_root = results_dir.clone();
    cfg.check_command = vec![script.to_string_lossy().into_owned()];
    cfg.timeout_seconds = 10;
    cfg.shutdown_grace_seconds = 1;

    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Production(FsConfig::default()))
        .with_process_session(CoreMode::Production(ProcessSessionConfig));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).map_err(|e| e.to_string())?)
        .map_err(|e| e.reason().to_string())?
        .register(register(cfg).map_err(|e| e.to_string())?)
        .map_err(|e| e.reason().to_string())?
        .freeze()
        .map_err(|e| e.reason().to_string())?;
    let (((), facade_factory), recipe) = frozen.into_factories();
    let facade = facade_factory.create().map_err(|e| e.to_string())?;
    let svc = recipe.bind(facade).create().map_err(|e| e.to_string())?;

    let delivery_cfg = DeliveryConfig {
        owner: "lrocha".into(),
        worker_id: "bdd-worker".into(),
        database: json!({}),
        projects: BTreeMap::new(),
        state_root: base.join("pub-state"),
        spool_root: base.join("spool"),
        results_root: results_dir,
        github_config_dir: base.join("gh"),
        jenkins_binary: PathBuf::new(),
        jenkins_binary_sha256: String::new(),
        jenkins_config: PathBuf::new(),
        verifier: script,
        policy_path: None,
        policy_sha256: None,
        verifier_sha256: None,
        jenkins_job: "forge-native-candidate".into(),
        verification_profile: NATIVE_PROFILE.into(),
        jenkins_instance: Some("primary".into()),
        ci_service: Some(CiServiceConfig {
            endpoint: format!("http://{}", svc.bound_addr()),
            token_file: token_path,
        }),
    };
    Ok((base, svc, delivery_cfg))
}

fn poll_jenkins_terminal(
    port: &mut ForgeJenkinsPort,
    params: &Value,
) -> Result<(String, Value), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some((kind, val)) = port.find(params).map_err(|e| e.to_string())? {
            if kind == "build" && val["building"] != Value::Bool(true) {
                return Ok((kind, val));
            }
        }
        if Instant::now() >= deadline {
            return Err("timed out polling ForgeJenkinsPort over forge-ci-service".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn boot_engine(
    mem_fs: MemoryFsClient,
    mem_proc: MemoryProcessSession,
    spy_rec: SessionSpyRecorder,
    state_dir: PathBuf,
    results_dir: PathBuf,
) -> Result<Arc<SupervisorEngine>, String> {
    let mut cfg = ServiceConfig::default_for_state_dir(&state_dir, "bdd-loopback-token-012345");
    cfg.results_root = results_dir;
    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Memory(mem_fs))
        .with_process_session(CoreMode::spy_memory(mem_proc, spy_rec));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).map_err(|e| e.to_string())?)
        .map_err(|e| e.reason().to_string())?
        .register(register(cfg.clone()).map_err(|e| e.to_string())?)
        .map_err(|e| e.reason().to_string())?
        .freeze()
        .map_err(|e| e.reason().to_string())?;
    let (((), facade_factory), _svc_recipe) = frozen.into_factories();
    let facade = facade_factory.create().map_err(|e| e.to_string())?;
    let engine = SupervisorEngine::start(cfg, facade).map_err(|e| e.to_string())?;
    let _ = (GROUP_ID, SERVICE_BINDING);
    Ok(engine)
}

fn poll_terminal(engine: &SupervisorEngine, run_number: u64) -> Result<RunRecord, String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(rec) = engine.get_by_run(run_number) {
            if rec.status.is_terminal() {
                return Ok(rec);
            }
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for run #{run_number}"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn bdd_forge_ci_service_scenarios() {
    let steps = Steps::<CiServiceWorld>::new()
        .given(
            "composition can wire the verifier supervisor over a passing memory process double",
            |w, _| {
                w.state_dir = PathBuf::from("/var/lib/forge-ci-service-bdd-1");
                w.results_dir = PathBuf::from("/var/lib/forge-results-bdd-1");
                w.mem_fs = MemoryFsClient::new();
                w.mem_fs.seed_file(
                    format!("/var/lib/forge-results-bdd-1/{ACTION_1}.json"),
                    format!(
                        r#"{{"action_id":"{ACTION_1}","status":"passed","cleanup_confirmed":true}}"#
                    )
                    .as_bytes(),
                );
                w.mem_proc = MemoryProcessSession::new();
                w.mem_proc.push_session(
                    vec![
                        (
                            StreamKind::Stdout,
                            StreamEvent::Chunk(b"native ok\n".to_vec()),
                        ),
                        (StreamKind::Stdout, StreamEvent::Eof),
                        (StreamKind::Stderr, StreamEvent::Eof),
                    ],
                    ExitStatus::Exited(0),
                );
                w.spy_rec = SessionSpyRecorder::new();
                w.engine = Some(boot_engine(
                    w.mem_fs.clone(),
                    w.mem_proc.clone(),
                    w.spy_rec.clone(),
                    w.state_dir.clone(),
                    w.results_dir.clone(),
                )?);
                Ok(())
            },
        )
        .when(
            "a caller submits an action over the loopback dispatch bridge with the real manifest digest",
            |w, _| {
                let engine = w.engine.as_ref().ok_or("engine missing")?.clone();
                let contract = build_manifest_contract(NATIVE_PROFILE, "branch/feature-agy")
                    .map_err(|e| e.to_string())?;
                w.expected_digest = contract.gate_manifest_sha256.clone();

                let bridge = build_bridge(engine.clone()).map_err(|e| e.to_string())?;
                let bad_req = Envelope::new(
                    Header::new(
                        RouteKey::new(ROUTE_SUBMIT, CONTRACT_VERSION).map_err(|e| e.to_string())?,
                        "bdd-bad",
                    )
                    .map_err(|e| e.to_string())?,
                    CiServicePayload::Submit(SubmitArgs {
                        action_id: ACTION_1.into(),
                        branch_scope: "branch/feature-agy".into(),
                        verification_profile: NATIVE_PROFILE.into(),
                        gate_manifest_sha256: Some("forge-sdlc-jenkins-v4:branch/feature-agy".into()),
                    }),
                );
                w.literal_rejected = bridge
                    .dispatch(bad_req, &VerifiedCallerContext::authenticated())
                    .is_err();

                let ok_req = Envelope::new(
                    Header::new(
                        RouteKey::new(ROUTE_SUBMIT, CONTRACT_VERSION).map_err(|e| e.to_string())?,
                        "bdd-ok",
                    )
                    .map_err(|e| e.to_string())?,
                    CiServicePayload::Submit(SubmitArgs {
                        action_id: ACTION_1.into(),
                        branch_scope: "branch/feature-agy".into(),
                        verification_profile: NATIVE_PROFILE.into(),
                        gate_manifest_sha256: Some(contract.gate_manifest_sha256),
                    }),
                );
                let res = bridge
                    .dispatch(ok_req, &VerifiedCallerContext::authenticated())
                    .map_err(|e| format!("{e:?}"))?;
                let run_number = match res.payload {
                    CiServiceResponse::Submitted { run, .. } => run.run_number,
                    other => return Err(format!("unexpected bridge response: {other:?}")),
                };
                w.run1 = Some(poll_terminal(&engine, run_number)?);
                engine.stop();
                Ok(())
            },
        )
        .then(
            "the single execution slot completes the run with a passed verdict and matching digest",
            |w, _| {
                let run = w.run1.as_ref().ok_or("run1 missing")?;
                let contract = build_manifest_contract(NATIVE_PROFILE, "branch/feature-agy")
                    .map_err(|e| e.to_string())?;
                validate_manifest_hash(&contract, Some(&run.gate_manifest_sha256))
                    .map_err(|e| e.to_string())?;
                ensure(
                    run.status == RunStatus::Passed
                        && run.verdict == Verdict::Passed
                        && run.cleanup_confirmed
                        && run.gate_manifest_sha256 == w.expected_digest
                        && run.gate_manifest_sha256.len() == 64,
                    format!("unexpected passing run: {run:?}"),
                )
            },
        )
        .then(
            "literal profile strings fail admission before touching the durable queue",
            |w, _| {
                let spy_len = w.spy_rec.entries().len();
                ensure(
                    w.literal_rejected && spy_len == 1,
                    format!(
                        "literal_rejected={}, spy_len={}",
                        w.literal_rejected, spy_len
                    ),
                )
            },
        )
        .given(
            "composition needs to wire a verifier double whose receipt omits cleanup confirmation",
            |w, _| {
                w.state_dir = PathBuf::from("/var/lib/forge-ci-service-bdd-2");
                w.results_dir = PathBuf::from("/var/lib/forge-results-bdd-2");
                w.mem_fs = MemoryFsClient::new();
                w.mem_fs.seed_file(
                    format!("/var/lib/forge-results-bdd-2/{ACTION_1}.json"),
                    format!(r#"{{"action_id":"{ACTION_1}","status":"passed"}}"#).as_bytes(),
                );
                w.mem_proc = MemoryProcessSession::new();
                w.mem_proc.push_session(
                    vec![
                        (StreamKind::Stdout, StreamEvent::Eof),
                        (StreamKind::Stderr, StreamEvent::Eof),
                    ],
                    ExitStatus::Exited(0),
                );
                w.mem_proc.push_session(
                    vec![
                        (StreamKind::Stdout, StreamEvent::Eof),
                        (StreamKind::Stderr, StreamEvent::Chunk(b"boom\n".to_vec())),
                        (StreamKind::Stderr, StreamEvent::Eof),
                    ],
                    ExitStatus::Exited(4),
                );
                w.spy_rec = SessionSpyRecorder::new();
                w.engine = Some(boot_engine(
                    w.mem_fs.clone(),
                    w.mem_proc.clone(),
                    w.spy_rec.clone(),
                    w.state_dir.clone(),
                    w.results_dir.clone(),
                )?);
                Ok(())
            },
        )
        .when(
            "the single-slot supervisor executes two submissions back to back",
            |w, _| {
                let engine = w.engine.as_ref().ok_or("engine missing")?.clone();
                let (r1, _) = engine
                    .submit(ACTION_1.into(), "main".into(), NATIVE_PROFILE.into(), None)
                    .map_err(|e| e.to_string())?;
                let (r2, _) = engine
                    .submit(ACTION_2.into(), "main".into(), NATIVE_PROFILE.into(), None)
                    .map_err(|e| e.to_string())?;
                w.run1 = Some(poll_terminal(&engine, r1.run_number)?);
                w.run2 = Some(poll_terminal(&engine, r2.run_number)?);
                engine.stop();
                Ok(())
            },
        )
        .then(
            "an exit zero with unconfirmed cleanup records a failed verdict",
            |w, _| {
                let r1 = w.run1.as_ref().ok_or("run1 missing")?;
                ensure(
                    r1.status == RunStatus::Failed
                        && r1.verdict == Verdict::Failed
                        && !r1.cleanup_confirmed
                        && r1.exit_code == Some(0),
                    format!("expected fail-closed run1: {r1:?}"),
                )
            },
        )
        .then(
            "a non-zero verifier process exit records its code as a failed run",
            |w, _| {
                let r2 = w.run2.as_ref().ok_or("run2 missing")?;
                ensure(
                    r2.status == RunStatus::Failed
                        && r2.verdict == Verdict::Failed
                        && r2.exit_code == Some(4),
                    format!("expected exit 4 failure: {r2:?}"),
                )
            },
        )
        .given(
            "composition needs to persist two queued actions after marking run one running on disk",
            |w, _| {
                w.state_dir = PathBuf::from("/var/lib/forge-ci-service-bdd-3");
                w.mem_fs = MemoryFsClient::new();
                let fs = FsService::from_io(w.mem_fs.clone());
                let mut ledger = DurableLedger::load_or_init(&fs, &w.state_dir)
                    .map_err(|e| e.to_string())?;
                ledger
                    .enqueue(
                        &fs,
                        EnqueueRequest {
                            action_id: ACTION_1.into(),
                            branch_scope: "main".into(),
                            verification_profile: NATIVE_PROFILE.into(),
                            supplied_manifest_sha256: None,
                            now_ms: 100,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                ledger
                    .enqueue(
                        &fs,
                        EnqueueRequest {
                            action_id: ACTION_2.into(),
                            branch_scope: "branch/feature-agy".into(),
                            verification_profile: NATIVE_PROFILE.into(),
                            supplied_manifest_sha256: None,
                            now_ms: 110,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                ledger.dequeue_next(&fs, 120).map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .when(
            "a fresh durable ledger starts from the persisted state directory",
            |w, _| {
                let fs = FsService::from_io(w.mem_fs.clone());
                let mut recovered = DurableLedger::load_or_init(&fs, &w.state_dir)
                    .map_err(|e| e.to_string())?;
                let next = recovered.dequeue_next(&fs, 200).map_err(|e| e.to_string())?;
                let (r3, _) = recovered
                    .enqueue(
                        &fs,
                        EnqueueRequest {
                            action_id: ACTION_3.into(),
                            branch_scope: "detached".into(),
                            verification_profile: NATIVE_PROFILE.into(),
                            supplied_manifest_sha256: None,
                            now_ms: 210,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                w.run2 = next;
                w.recovered_next = Some(r3);
                w.recovered_ledger = Some(recovered);
                Ok(())
            },
        )
        .then(
            "recovery marks the interrupted active run failed while preserving pending queue order",
            |w, _| {
                let ledger = w.recovered_ledger.as_ref().ok_or("ledger missing")?;
                let r1 = ledger.get_by_run(1).ok_or("run 1 missing")?;
                let r2 = w.run2.as_ref().ok_or("run 2 missing")?;
                ensure(
                    r1.status == RunStatus::Interrupted
                        && r1.verdict == Verdict::Failed
                        && r2.run_number == 2
                        && r2.action_id == ACTION_2,
                    format!("unexpected recovery: r1={r1:?}, r2={r2:?}"),
                )
            },
        )
        .then(
            "the next run number advances monotonically without reusing prior numbers",
            |w, _| {
                let r3 = w.recovered_next.as_ref().ok_or("run 3 missing")?;
                let ledger = w.recovered_ledger.as_ref().ok_or("ledger missing")?;
                ensure(
                    r3.run_number == 3 && ledger.next_run_number() == 4,
                    format!("unexpected monotonic numbering: r3={r3:?}"),
                )
            },
        )
        .given(
            "composition can record a completed verifier run against Jenkins shadow builds",
            |w, _| {
                w.state_dir = PathBuf::from("/var/lib/forge-ci-service-bdd-4");
                w.results_dir = PathBuf::from("/var/lib/forge-results-bdd-4");
                w.mem_fs = MemoryFsClient::new();
                w.mem_fs.seed_file(
                    format!("/var/lib/forge-results-bdd-4/{ACTION_1}.json"),
                    format!(
                        r#"{{"action_id":"{ACTION_1}","status":"passed","cleanup_confirmed":true}}"#
                    )
                    .as_bytes(),
                );
                w.mem_proc = MemoryProcessSession::new();
                w.mem_proc.push_session(
                    vec![
                        (StreamKind::Stdout, StreamEvent::Eof),
                        (StreamKind::Stderr, StreamEvent::Eof),
                    ],
                    ExitStatus::Exited(0),
                );
                w.spy_rec = SessionSpyRecorder::new();
                let engine = boot_engine(
                    w.mem_fs.clone(),
                    w.mem_proc.clone(),
                    w.spy_rec.clone(),
                    w.state_dir.clone(),
                    w.results_dir.clone(),
                )?;
                let (r1, _) = engine
                    .submit(
                        ACTION_1.into(),
                        "branch/feature-agy".into(),
                        NATIVE_PROFILE.into(),
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                w.run1 = Some(poll_terminal(&engine, r1.run_number)?);
                w.engine = Some(engine);
                Ok(())
            },
        )
        .when(
            "callers report both a matching Jenkins success build and a diverging build result",
            |w, _| {
                let engine = w.engine.as_ref().ok_or("engine missing")?.clone();
                let m = engine
                    .record_shadow(
                        1,
                        &JenkinsShadowVerdict {
                            build_number: Some(401),
                            result: "SUCCESS".into(),
                            cleanup_confirmed: true,
                            branch_scope: Some("branch/feature-agy".into()),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                w.shadow_matched = Some(m.shadow);

                let d = engine
                    .record_shadow(
                        1,
                        &JenkinsShadowVerdict {
                            build_number: Some(402),
                            result: "FAILURE".into(),
                            cleanup_confirmed: false,
                            branch_scope: Some("main".into()),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                w.shadow_diverged = Some(d.shadow);
                engine.stop();
                Ok(())
            },
        )
        .then(
            "the matched comparison stays recorded alongside the original run summary",
            |w, _| {
                ensure(
                    matches!(
                        w.shadow_matched,
                        Some(ShadowComparison::Matched {
                            jenkins_build: Some(401)
                        })
                    ),
                    format!("expected Matched, got {:?}", w.shadow_matched),
                )
            },
        )
        .then(
            "any Jenkins result or scope difference captures an explicit divergence list",
            |w, _| {
                ensure(
                    matches!(
                        &w.shadow_diverged,
                        Some(ShadowComparison::Diverged {
                            jenkins_build: Some(402),
                            differences,
                        }) if differences.len() == 3
                    ),
                    format!("expected 3 divergences, got {:?}", w.shadow_diverged),
                )
            },
        )
        .given(
            "composition can wire the publication Jenkins port to a live loopback verifier service",
            |w, _| {
                let (base, svc, cfg) = start_live_loopback_fixture("branch", true)?;
                w.pub_tmp = Some(base);
                w.pub_service = Some(svc);
                w.pub_delivery_cfg = Some(cfg);
                Ok(())
            },
        )
        .when(
            "the publisher submits and polls a branch scope build through the client port",
            |w, _| {
                let cfg = w.pub_delivery_cfg.as_ref().ok_or("delivery cfg missing")?.clone();
                let action_dir = cfg.state_root.join("actions").join(ACTION_1);
                std::fs::create_dir_all(&action_dir).map_err(|e| e.to_string())?;
                let params = json!({
                    "FORGE_ACTION_ID": ACTION_1,
                    "FORGE_WORKFLOW_ID": "00000000-0000-4000-8000-000000000201",
                    "FORGE_CANDIDATE_COMMIT": "a".repeat(40),
                    "FORGE_CANDIDATE_TREE": "b".repeat(40),
                    "FORGE_EXPECTED_MAIN": "c".repeat(40),
                    "FORGE_GATE_MANIFEST": format!("{NATIVE_PROFILE}:branch/feature-agy"),
                    "FORGE_CORRELATION_ID": "00000000-0000-4000-8000-000000000202",
                });
                let mut port = ForgeJenkinsPort::new(cfg, Box::new(UnusedCommandExec), None);
                let run_num = port.submit(&params).map_err(|e| e.to_string())?;
                let (kind, val) = poll_jenkins_terminal(&mut port, &params)?;

                let mut tracker = LifecycleTracker::new(
                    action_dir,
                    ACTION_1,
                    "homelab",
                    "primary",
                    "forge-native-candidate",
                    &"a".repeat(40),
                    None,
                    Some("00000000-0000-4000-8000-000000000202".into()),
                    Some("feature/agy".into()),
                    Some("branch/feature-agy".into()),
                );
                let obs = json!({
                    "status": "passed",
                    "receipt": {
                        "queue_id": val["queue_id"],
                        "build_number": val["number"],
                        "result": val["result"],
                    }
                });
                w.pub_lifecycle_kinds = tracker.observe(&obs);
                w.pub_lifecycle_build = val["number"].as_i64();
                w.pub_run_number = Some(run_num);
                w.pub_observed = Some((kind, val));
                if let Some(mut svc) = w.pub_service.take() {
                    svc.stop();
                }
                if let Some(dir) = w.pub_tmp.take() {
                    let _ = std::fs::remove_dir_all(dir);
                }
                Ok(())
            },
        )
        .then(
            "lifecycle event tracking records queue and build completion against the run number",
            |w, _| {
                let (kind, val) = w.pub_observed.as_ref().ok_or("observed missing")?;
                ensure(
                    kind == "build"
                        && val["result"] == "SUCCESS"
                        && w.pub_run_number == Some(1)
                        && w.pub_lifecycle_build == Some(1)
                        && w.pub_lifecycle_kinds
                            == vec!["build_queued", "build_started", "build_completed"],
                    format!(
                        "unexpected branch lifecycle: run={:?}, kinds={:?}, val={val:?}",
                        w.pub_run_number, w.pub_lifecycle_kinds
                    ),
                )
            },
        )
        .given(
            "composition needs to leave the main verifier receipt absent when the script exits zero",
            |w, _| {
                let (base, svc, cfg) = start_live_loopback_fixture("main-no-receipt", false)?;
                w.pub_tmp = Some(base);
                w.pub_service = Some(svc);
                w.pub_delivery_cfg = Some(cfg);
                Ok(())
            },
        )
        .when(
            "the publisher submits and polls the main build against the verifier service",
            |w, _| {
                let cfg = w.pub_delivery_cfg.as_ref().ok_or("delivery cfg missing")?.clone();
                let params = json!({
                    "FORGE_ACTION_ID": ACTION_2,
                    "FORGE_WORKFLOW_ID": "00000000-0000-4000-8000-000000000301",
                    "FORGE_CANDIDATE_COMMIT": "a".repeat(40),
                    "FORGE_CANDIDATE_TREE": "b".repeat(40),
                    "FORGE_EXPECTED_MAIN": "a".repeat(40),
                    "FORGE_GATE_MANIFEST": format!("{NATIVE_PROFILE}:main"),
                    "FORGE_CORRELATION_ID": "00000000-0000-4000-8000-000000000302",
                });
                let mut port = ForgeJenkinsPort::new(cfg, Box::new(UnusedCommandExec), None);
                let run_num = port.submit(&params).map_err(|e| e.to_string())?;
                let (kind, val) = poll_jenkins_terminal(&mut port, &params)?;
                w.pub_run_number = Some(run_num);
                w.pub_observed = Some((kind, val));
                if let Some(mut svc) = w.pub_service.take() {
                    svc.stop();
                }
                if let Some(dir) = w.pub_tmp.take() {
                    let _ = std::fs::remove_dir_all(dir);
                }
                Ok(())
            },
        )
        .then(
            "the port reports a failed build result without accepting an unreceipted pass",
            |w, _| {
                let (kind, val) = w.pub_observed.as_ref().ok_or("observed missing")?;
                ensure(
                    kind == "build" && w.pub_run_number == Some(1) && val["result"] == "FAILURE",
                    format!("expected fail-closed FAILURE, got {kind} {val:?}"),
                )
            },
        );

    verify(FEATURE, &steps).expect("forge_ci_service.feature passes");
}
