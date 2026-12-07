//! Step bindings for features/forge_work_publication.feature, driving the real
//! `forge_work::publication::boot` module, 2-stage recipes, `PublicationFsRequest`
//! `IoClient`, and `boot::memory` in-memory doubles.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::publication::boot::memory::{
    register as register_memory, FakeStore, MemoryPublicationFs, MemorySeed, StubExec,
};
use forge_work::publication::boot::{
    register, register_with, BootError, Config, PublicationFsRequest, PublicationFsResponse,
};
use forge_work::publication::jenkins_observer::ObserverExecute;
use forge_work::publication::publication_clients::{
    CommandExecutor, PublicationError, PublicationResult,
};
use forge_work::publication::publication_config::parse_config as parse_publication_config;
use forge_work::publication::trusted_delivery::{DeliveryConfig, ForgeJenkinsPort};
use forge_work::publication::trusted_delivery_provider::TrustedDeliveryPort;
use forge_work::publication::verifier_parity::VerifierAstPort;
use forge_work::worker::config::WorkerConfig;
use forge_work::worker::config_profile::{AccountConfig, DatabaseConfig, WorkerProfile};
use forge_work::worker::WorkerError;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct MergeExec {
    head_sha: String,
    push_calls: Arc<Mutex<usize>>,
}

impl CommandExecutor for MergeExec {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.iter().any(|arg| arg == "push") {
            *self.push_calls.lock().unwrap() += 1;
        }
        if argv.iter().any(|arg| arg == "api") {
            return Ok(serde_json::to_vec(&json!({
                "ref": "refs/heads/main",
                "object": {"type": "commit", "sha": self.head_sha},
            }))
            .unwrap());
        }
        if argv.iter().any(|arg| arg == "rev-parse") {
            return Ok(self.head_sha.as_bytes().to_vec());
        }
        Err(PublicationError::new("unexpected_call"))
    }
}

struct NoopMergeExec;

impl CommandExecutor for NoopMergeExec {
    fn execute(
        &mut self,
        _argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        Ok(Vec::new())
    }
}

#[derive(Default)]
struct World {
    freeze_failed: bool,
    duplicate_refused: bool,
    factories_built: bool,
    register_succeeded: bool,
    construction_error: bool,
    observer_output: Option<Vec<u8>>,
    observer_error: Option<String>,
    executor_calls: usize,
    ast_value: Option<Value>,
    ast_error: Option<String>,
    merge_error: Option<String>,
    merge_push_calls: usize,
    github_default_checks: Vec<String>,
    jenkins_legacy_checks: Vec<String>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the publication boot group needs its upstream bindings",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the publication boot group can register alongside upstream memory doubles",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the publication boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the publication observer can run over an injected executor",
            |_, _| Ok(()),
        )
        .given(
            "the historical verifier factory can parse policy source",
            |_, _| Ok(()),
        )
        .given(
            "the trusted delivery merge port can read the current main head",
            |_, _| Ok(()),
        )
        .given(
            "the publication config parser can build default hosted check plans",
            |_, _| Ok(()),
        )
        .when("publication is staged alone and frozen", |w, _| {
            let reg = Registry::new()
                .register(register(Config::default()).map_err(|e| e.to_string())?)
                .map_err(|e| format!("{:?}", e.reason()))?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "both groups are staged and publication is submitted a second time",
            |w, _| {
                let reg = Registry::new()
                    .register(register_memory(MemorySeed::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .register(register(Config::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("{:?}", e.reason()))?;
                match reg.register(register(Config::default()).map_err(|e| e.to_string())?) {
                    Ok(_) => w.duplicate_refused = false,
                    Err(rejected) => {
                        w.duplicate_refused = true;
                        let frozen = rejected
                            .into_parts()
                            .0
                            .freeze()
                            .map_err(|e| format!("{e:?}"))?;
                        let (((), up), pub_factories) = frozen.into_factories();
                        let exec = up.process_exec.create().map_err(|e| e.to_string())?;
                        let store = up.store.create().map_err(|e| e.to_string())?;
                        let fs = up.fs.create().map_err(|e| e.to_string())?;
                        let _obs = Singleton::new(
                            pub_factories
                                .observer_exec
                                .bind(exec.clone())
                                .create()
                                .map_err(|e| e.to_string())?,
                        );
                        let _ast = Transient::new(pub_factories.ast_port)
                            .acquire()
                            .map_err(|e| e.to_string())?;
                        let delivery = pub_factories
                            .delivery
                            .bind(store.clone(), fs)
                            .create()
                            .map_err(|e| e.to_string())?;
                        let _ = delivery
                            .fs
                            .execute(PublicationFsRequest::WriteDurableJson {
                                path: PathBuf::from("/var/lib/forge/publication/bdd.json"),
                                value: json!({"ok": true}),
                                group: None,
                                mode: 0o600,
                            })
                            .map_err(|e| e.to_string())?;
                        let _merge = pub_factories
                            .merge
                            .bind(store, exec)
                            .create()
                            .map_err(|e| e.to_string())?;
                        w.factories_built = true;
                    }
                }
                Ok(())
            },
        )
        .when(
            "publication is staged with a nonexistent absolute state directory",
            |w, _| {
                let group = register(Config::new("/nonexistent/forge-bdd-publication-state"))
                    .map_err(|e| e.to_string())?;
                w.register_succeeded = true;
                let frozen = Registry::new()
                    .register(register_memory(MemorySeed::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .register(group)
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("{e:?}"))?;
                let (((), _up), pub_factories) = frozen.into_factories();
                w.construction_error =
                    matches!(pub_factories.fs.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "the observer runs a command that exits with zero status",
            |w, _| {
                let stub = StubExec::ok(0, b"observer-ok", b"");
                let fs = MemoryPublicationFs::new();
                let store = Arc::new(FakeStore::new());
                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), stub.clone(), fs, store.clone(), store)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("{e:?}"))?;
                let ((), factories) = frozen.into_factories();
                let provider = Singleton::new(
                    factories
                        .observer_exec
                        .create()
                        .map_err(|e| e.to_string())?,
                );
                let obs = provider.acquire().unwrap();
                match obs.execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0) {
                    Ok(bytes) => w.observer_output = Some(bytes),
                    Err(err) => w.observer_error = Some(format!("{err:?}")),
                }
                let fs_client = factories.fs.create().map_err(|e| e.to_string())?;
                let _ = fs_client
                    .execute(PublicationFsRequest::WriteDurableJson {
                        path: PathBuf::from("/var/lib/forge/publication/ok.json"),
                        value: json!({"status": "ok"}),
                        group: None,
                        mode: 0o600,
                    })
                    .map_err(|e| e.to_string())?;
                let _ = matches!(
                    fs_client.execute(PublicationFsRequest::ReadPrivate {
                        path: PathBuf::from("/var/lib/forge/publication/ok.json"),
                        maximum: 1024,
                        owner: None,
                    }),
                    Ok(PublicationFsResponse::Bytes(_))
                );
                w.executor_calls = stub.call_count();
                Ok(())
            },
        )
        .when(
            "the executor reports a time-bound protocol error",
            |w, _| {
                let stub = StubExec::err(WorkerError::Protocol(
                    "command exceeded its time bound".into(),
                ));
                let store = Arc::new(FakeStore::new());
                let frozen = Registry::new()
                    .register(
                        register_with(
                            Config::default(),
                            stub.clone(),
                            MemoryPublicationFs::new(),
                            store.clone(),
                            store,
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("{e:?}"))?;
                let ((), factories) = frozen.into_factories();
                let obs = factories
                    .observer_exec
                    .create()
                    .map_err(|e| e.to_string())?;
                if let Err(err) = obs.execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0) {
                    w.observer_error = Some(format!("{err:?}"));
                }
                w.executor_calls = stub.call_count();
                Ok(())
            },
        )
        .when("the observer is given an empty argument list", |w, _| {
            let stub = StubExec::ok(0, b"never-called", b"");
            let store = Arc::new(FakeStore::new());
            let frozen = Registry::new()
                .register(
                    register_with(
                        Config::default(),
                        stub.clone(),
                        MemoryPublicationFs::new(),
                        store.clone(),
                        store,
                    )
                    .map_err(|e| e.to_string())?,
                )
                .map_err(|e| format!("{:?}", e.reason()))?
                .freeze()
                .map_err(|e| format!("{e:?}"))?;
            let ((), factories) = frozen.into_factories();
            let obs = factories
                .observer_exec
                .create()
                .map_err(|e| e.to_string())?;
            if let Err(err) = obs.execute(&[], &[], 5.0) {
                w.observer_error = Some(format!("{err:?}"));
            }
            w.executor_calls = stub.call_count();
            Ok(())
        })
        .when(
            "the historical policy parser reads valid source and then encounters invalid syntax",
            |w, _| {
                let frozen = Registry::new()
                    .register(register_memory(MemorySeed::default()).unwrap())
                    .unwrap()
                    .register(register(Config::default()).unwrap())
                    .unwrap()
                    .freeze()
                    .unwrap();
                let (_, factories) = frozen.into_factories();
                let parser = factories.ast_port.create().unwrap();
                w.ast_value = Some(parser.parse(b"pass\n")?);
                w.ast_error = parser.parse(b"def (").err();
                Ok(())
            },
        )
        .when(
            "merge is attempted with verification missing cleanup confirmation",
            |w, _| {
                let head = "b".repeat(40);
                let commit = "a".repeat(40);
                let tree = "c".repeat(40);
                let gate = "e".repeat(64);
                let config = DeliveryConfig::parse(&json!({
                    "owner": "owner-1",
                    "worker_id": "worker-1",
                    "database": {
                        "host": "/var/run/postgresql",
                        "port": 5432,
                        "name": "forge_agent",
                        "user": "forge_coding_reconciler"
                    },
                    "projects": {
                        "homelab": {
                            "repository": "lrocha/homelab",
                            "canonical_repo": "/tmp/homelab"
                        }
                    },
                    "state_root": "/tmp/state",
                    "spool_root": "/tmp/spool",
                    "results_root": "/tmp/results",
                    "github_config_dir": "/tmp/gh",
                    "jenkins_binary": "/usr/bin/jenkins",
                    "jenkins_binary_sha256": "a".repeat(64),
                    "jenkins_config": "/tmp/jenkins.json",
                    "verifier": "/tmp/verify.py"
                }))
                .map_err(|e| e.to_string())?;
                let push_calls = Arc::new(Mutex::new(0usize));
                let jenkins = ForgeJenkinsPort::new(config.clone(), Box::new(NoopMergeExec), None);
                let exec = Box::new(MergeExec {
                    head_sha: head.clone(),
                    push_calls: Arc::clone(&push_calls),
                });
                let mut port = TrustedDeliveryPort::new(config, jenkins, exec, None);
                let request = json!({
                    "project_alias": "homelab",
                    "workflow_id": "11111111-1111-4111-8111-111111111111",
                    "candidate_commit": commit,
                    "candidate_tree": tree,
                    "integration_base": head,
                    "gate_manifest_sha256": gate,
                    "verification": {
                        "result": "SUCCESS",
                        "candidate_commit": commit,
                        "candidate_tree": tree,
                        "gate_manifest_sha256": gate,
                    },
                });
                w.merge_error = port
                    .merge(&request, &|| Ok(()))
                    .err()
                    .map(|e| e.to_string());
                w.merge_push_calls = *push_calls.lock().unwrap();
                Ok(())
            },
        )
        .when(
            "a GitHub publication config and a legacy Jenkins config omit explicit hosted checks",
            |w, _| {
                let worker = WorkerConfig {
                    worker_id: "worker-1".to_string(),
                    owner: "owner".to_string(),
                    database: DatabaseConfig {
                        host: PathBuf::from("/run/postgresql"),
                        port: 5432,
                        name: "forge".to_string(),
                        user: "forge".to_string(),
                        reconciler_user: "forge_coding_reconciler".to_string(),
                        passfile: None,
                    },
                    account: AccountConfig {
                        user: "forge".to_string(),
                        uid: 1000,
                        gid: 1000,
                        home: PathBuf::from("/home/forge"),
                    },
                    workspace_root: PathBuf::from("/srv/workspaces"),
                    state_root: PathBuf::from("/srv/state"),
                    projects: vec![("homelab".to_string(), PathBuf::from("/srv/homelab"))],
                    profiles: vec![WorkerProfile::new(
                        "codex-primary".to_string(),
                        "codex".to_string(),
                        "gpt".to_string(),
                        vec!["plan".to_string()],
                        None,
                        Vec::new(),
                        None,
                    )
                    .map_err(|e| e.to_string())?],
                    binaries: Vec::new(),
                    allow_implement: false,
                    usage: None,
                    autonomous_projects: vec!["homelab".to_string()],
                    codex_session_ttl_seconds: 3600,
                    usage_only_profiles: Vec::new(),
                    external_reviews: false,
                    grok_transport: "headless-v1".to_string(),
                    resource_profile: "forge-native".to_string(),
                    build_results_root: None,
                    source_path: None,
                };
                let gh_cfg = parse_publication_config(
                    &json!({
                        "worker_config": "/srv/worker.json",
                        "repositories": {"homelab": "roachmaster/homelab"},
                        "github_config_dir": "/home/forge/.config/gh",
                    }),
                    &worker,
                    None,
                )?;
                let jenkins_cfg = parse_publication_config(
                    &json!({
                        "worker_config": "/srv/worker.json",
                        "repositories": {"homelab": "roachmaster/homelab"},
                        "github_config_dir": "/home/forge/.config/gh",
                        "hosted_provider": "jenkins",
                        "jenkins_delivery_config": "/srv/delivery.json",
                    }),
                    &worker,
                    None,
                )?;
                w.github_default_checks = gh_cfg
                    .required_hosted_checks
                    .into_iter()
                    .map(|row| row[2].clone())
                    .collect();
                w.jenkins_legacy_checks = jenkins_cfg
                    .required_hosted_checks
                    .into_iter()
                    .map(|row| row[2].clone())
                    .collect();
                Ok(())
            },
        )
        .then(
            "freeze fails because an upstream binding is missing",
            |w, _| {
                ensure(
                    w.freeze_failed,
                    "freeze succeeded without upstream bindings",
                )
            },
        )
        .then(
            "the duplicate is refused and the frozen factories construct cleanly",
            |w, _| {
                ensure(
                    w.duplicate_refused,
                    "duplicate publication group was not refused",
                )?;
                ensure(w.factories_built, "frozen factories failed to construct")
            },
        )
        .then(
            "staging succeeds while filesystem factory creation reports a construction error",
            |w, _| {
                ensure(w.register_succeeded, "register did not succeed")?;
                ensure(
                    w.construction_error,
                    "FsFactory::create did not fail with BootError::Construction",
                )
            },
        )
        .then(
            "the observer returns the captured stdout payload",
            |w, _| {
                let bytes = w
                    .observer_output
                    .as_ref()
                    .ok_or("missing observer output")?;
                ensure(
                    bytes == b"observer-ok",
                    format!("unexpected output: {:?}", String::from_utf8_lossy(bytes)),
                )?;
                ensure(
                    w.executor_calls == 1,
                    format!("calls was {}", w.executor_calls),
                )
            },
        )
        .then("the observer reports a timed-out command", |w, _| {
            let err = w.observer_error.as_ref().ok_or("missing observer error")?;
            ensure(
                err.contains("Observer command timed out"),
                format!("unexpected error: {err}"),
            )
        })
        .then(
            "the observer refuses the command with zero executor calls",
            |w, _| {
                let err = w.observer_error.as_ref().ok_or("missing observer error")?;
                ensure(
                    err.contains("Empty observer command"),
                    format!("unexpected error: {err}"),
                )?;
                ensure(
                    w.executor_calls == 0,
                    format!("calls was {}", w.executor_calls),
                )
            },
        )
        .then(
            "the first call yields the parsed module and the second returns the parser error",
            |w, _| {
                let ast = w.ast_value.as_ref().ok_or("missing parsed AST")?;
                ensure(ast["_type"] == "Module", format!("unexpected AST: {ast}"))?;
                let err = w.ast_error.as_ref().ok_or("missing AST syntax error")?;
                ensure(
                    err.contains("Invalid historical verifier syntax"),
                    format!("unexpected AST error: {err}"),
                )
            },
        )
        .then(
            "the merge port refuses the verification with zero pushes",
            |w, _| {
                let err = w
                    .merge_error
                    .as_ref()
                    .ok_or("merge succeeded without cleanup_confirmed")?;
                ensure(
                    err.contains("Merge lacks an exact-source successful verification"),
                    format!("unexpected merge error: {err}"),
                )?;
                ensure(
                    w.merge_push_calls == 0,
                    format!("expected 0 pushes, saw {}", w.merge_push_calls),
                )
            },
        )
        .then(
            "GitHub expects browser-harness while legacy Jenkins retains real-browser",
            |w, _| {
                ensure(
                    w.github_default_checks
                        == vec![
                            "check".to_string(),
                            "pr-fast-gate".to_string(),
                            "browser-harness".to_string(),
                        ],
                    format!("unexpected GitHub checks: {:?}", w.github_default_checks),
                )?;
                ensure(
                    w.jenkins_legacy_checks
                        == vec![
                            "check".to_string(),
                            "pr-fast-gate".to_string(),
                            "real-browser".to_string(),
                        ],
                    format!(
                        "unexpected legacy Jenkins checks: {:?}",
                        w.jenkins_legacy_checks
                    ),
                )
            },
        )
}

#[test]
fn forge_work_publication_feature() {
    let report = verify(
        include_str!("../features/forge_work_publication.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("forge_work_publication.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 9);
}
