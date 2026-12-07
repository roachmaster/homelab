use super::*;

#[test]
fn native_actor_file_bound_preserves_digest_owner_mode_and_inode_guards() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("forge-actor-bound-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("actor");
    let built = std::env::var_os("FORGE_ACTOR_TEST_ARTIFACTS").map(std::path::PathBuf::from);
    let binary = match built {
        Some(root) => std::fs::read(root.join("bin/forge-portal-release-actor")).unwrap(),
        None => {
            let mut b = vec![0; 1024 * 1024 + 8];
            b[..4].copy_from_slice(b"\x7fELF");
            b
        }
    };
    assert!(
        binary.starts_with(b"\x7fELF")
            && binary.len() > 1024 * 1024
            && binary.len() <= MAX_ACTOR_BYTES
    );
    std::fs::write(&path, &binary).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let owner = effective_uid();
    let sha = sha256_hex(&binary);
    assert!(read_private(&path, 1024 * 1024, Some(owner)).is_err());
    assert!(validate_actor_file(&path, &sha, owner).is_ok());
    assert!(validate_actor_file(&path, &"0".repeat(64), owner).is_err());
    assert!(validate_actor_file(&path, &sha, owner.wrapping_add(1)).is_err());
    for mode in [0o644, 0o777] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(validate_actor_file(&path, &sha, owner).is_err());
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let linked = root.join("linked");
    std::fs::hard_link(&path, &linked).unwrap();
    assert!(validate_actor_file(&path, &sha, owner).is_err());
    std::fs::remove_file(&linked).unwrap();
    std::os::unix::fs::symlink(&path, &linked).unwrap();
    assert!(validate_actor_file(&linked, &sha, owner).is_err());
    std::fs::remove_file(&linked).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(MAX_ACTOR_BYTES as u64 + 1)
        .unwrap();
    assert!(validate_actor_file(&path, &sha, owner).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

fn identity() -> Value {
    json!({
        "release_id": "123e4567-e89b-42d3-a456-426614174000",
        "verification_id": "123e4567-e89b-42d3-a456-426614174001",
        "owner_id": "leonardo",
        "project_alias": "homelab",
        "commit_sha": "a".repeat(40),
        "tree_sha": "b".repeat(40),
        "ci_action_id": "123e4567-e89b-42d3-a456-426614174002",
        "ci_receipt_sha256": "c".repeat(64),
        "gate_manifest_sha256": format!("forge-sdlc-jenkins-v2:branch:{}", "d".repeat(64)),
    })
}

#[test]
fn authority_requires_bounded_generation_and_uuid_token() {
    let valid = json!({
        "generation": 3,
        "lease_token": "123e4567-e89b-42d3-a456-426614174000",
    });
    assert!(release_authority(Some(&valid)).is_ok());
    let mut bad = valid.clone();
    bad["generation"] = json!(0);
    assert!(release_authority(Some(&bad)).is_err());
    let mut extra = valid.clone();
    extra["extra"] = json!(1);
    assert!(release_authority(Some(&extra)).is_err());
}

#[test]
fn plan_digest_binds_the_unsigned_plan() {
    let identity = identity();
    let mut plan = identity.clone();
    plan["version"] = json!(1);
    plan["policy"] = json!(POLICY);
    plan["artifact_manifest_sha256"] = json!("f".repeat(64));
    plan["plan_sha256"] = json!("0".repeat(64));
    let unsigned = Value::Object(
        plan.as_object()
            .expect("object")
            .iter()
            .filter(|(key, _)| key.as_str() != "plan_sha256")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    plan["plan_sha256"] = json!(sha256_hex(&canonical_bytes(&unsigned)));
    assert!(ReleaseProvider::plan_valid(&identity, &plan).is_ok());
    plan["commit_sha"] = json!("0".repeat(40));
    assert!(ReleaseProvider::plan_valid(&identity, &plan).is_err());
}

#[test]
fn actor_command_with_enforces_cleared_env_cap_group_teardown_and_truncation() {
    let double = forge_clients::process::boot::memory::MemoryProcessClient::new();
    double.push_exit(0, b"{\"ok\":true}", b"");
    double.push_truncated(
        forge_clients::process::ExitStatus::Exited(0),
        vec![b'a'; 128],
        Vec::new(),
        true,
        false,
    );
    double.push_timeout(Duration::from_secs(5), true);
    double.push_timeout(Duration::from_secs(5), false);

    let argv = vec![
        ACTOR.to_string(),
        "--action".to_string(),
        "ping".to_string(),
    ];
    let env = vec![("FORGE_ROLE".to_string(), "release".to_string())];

    let ok = actor_command_with(&double, &argv, &env, b"{}", 5.0).unwrap();
    assert_eq!(ok, b"{\"ok\":true}");

    assert_eq!(
        actor_command_with(&double, &argv, &env, b"{}", 5.0)
            .unwrap_err()
            .code(),
        "release_actor_output_limit"
    );
    assert_eq!(
        actor_command_with(&double, &argv, &env, b"{}", 5.0)
            .unwrap_err()
            .code(),
        "release_actor_timeout"
    );
    assert_eq!(
        actor_command_with(&double, &argv, &env, b"{}", 5.0)
            .unwrap_err()
            .code(),
        "release_actor_process_unstopped"
    );

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 4);
    assert_eq!(
        recorded[0].stdio,
        StdioPolicy::Capture {
            max_stdout: Some(MAX_ACTOR_OUTPUT),
            max_stderr: None,
            discard_stderr: true,
        }
    );
    assert_eq!(
        recorded[0].teardown,
        TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        }
    );
    assert_eq!(recorded[0].stdin, StdinPolicy::Bytes(b"{}".to_vec()));
    assert!(matches!(recorded[0].env, EnvPolicy::Cleared { .. }));
}

#[test]
fn actor_command_with_facade_routes_through_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessSpyRecorder;
    use forge_core::bootstrap::Registry;
    use forge_core::provider::Factory;

    let double = MemoryProcessClient::new();
    double.push_exit(0, b"{\"actor\":\"ok\"}", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));
    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), facade_factory) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    let out = actor_command_with_facade(
        &facade,
        &[ACTOR.to_string(), "--action".into(), "ping".into()],
        &[],
        b"{}",
        5.0,
    )
    .unwrap();
    assert_eq!(out, b"{\"actor\":\"ok\"}");
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(recorder.entries()[0].request.argv[0], ACTOR);
}

struct StubActorPort {
    responses: std::collections::VecDeque<Result<Value, String>>,
    valid: bool,
}

impl ActorPort for StubActorPort {
    fn validate(&self) -> Result<(), String> {
        if self.valid {
            Ok(())
        } else {
            Err("actor invalid".into())
        }
    }

    fn call(
        &mut self,
        _action: &str,
        _release_id: &str,
        _job: &Value,
        _plan: Option<&Value>,
        _authority: &Value,
    ) -> Result<Value, String> {
        self.responses
            .pop_front()
            .unwrap_or_else(|| Err("unexpected actor call".into()))
    }
}

#[test]
fn release_provider_plan_activate_reconcile_and_rollback_cover_observations() {
    use crate::publication::publication_clients::PublicationResult;
    use crate::worker::config::parse_config as parse_worker_config;

    let mut id = identity();
    id["gate_manifest_sha256"] = json!("e".repeat(64));
    let mut plan = id.clone();
    plan["version"] = json!(1);
    plan["policy"] = json!(POLICY);
    plan["artifact_manifest_sha256"] = json!("f".repeat(64));
    plan["plan_sha256"] = json!("0".repeat(64));
    let unsigned = Value::Object(
        plan.as_object()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.as_str() != "plan_sha256")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    );
    plan["plan_sha256"] = json!(sha256_hex(&canonical_bytes(&unsigned)));

    let worker = parse_worker_config(&json!({
        "worker_id": "w1",
        "owner": "leonardo",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "u"},
        "account": {"user": "forgeqa", "uid": 1000, "gid": 1000, "home": "/srv/home"},
        "workspace_root": "/srv/ws",
        "state_root": "/srv/state",
        "projects": {"homelab": "/srv/source"},
        "profiles": {"codex-primary": {"backend": "codex", "model": "fixture", "modes": ["plan"]}},
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let branch =
        crate::publication::ci_contract::CiGateContractFactory::new("forge-sdlc-jenkins-v4")
            .unwrap()
            .create()
            .plan("detached")
            .unwrap();
    let mut cfg = crate::publication::publication_config::parse_config(
        &json!({
            "worker_config": "/srv/worker.json",
            "repositories": {"homelab": "lrocha/homelab"},
            "github_config_dir": "/srv/home/.config/gh",
            "merge_enabled": true,
            "hosted_provider": "jenkins",
            "jenkins_delivery_config": "/srv/branch.json",
            "post_merge_enabled": true,
            "post_merge_jenkins_delivery_config": "/srv/main.json",
            "jenkins_verification_profile": "forge-sdlc-jenkins-v4",
            "jenkins_verification_scope": "branch",
            "checks": branch.checks,
            "required_hosted_checks": branch.required_hosted_checks(),
            "delivery_enabled": true,
            "release_enabled": true,
            "release_actor_sha256": "e".repeat(64),
        }),
        &worker,
        None,
    )
    .unwrap();

    // Disabled config fails factory.
    cfg.release_enabled = false;
    assert!(create_release_provider(
        &cfg,
        Box::new(StubActorPort {
            responses: Default::default(),
            valid: true,
        }),
    )
    .is_err());
    cfg.release_enabled = true;

    let mut receipt = plan.clone();
    receipt["unit"] = json!("homelab-web.service");
    receipt["health_confirmed"] = json!(true);
    receipt["entry_bridge_confirmed"] = json!(true);
    receipt["cleanup_confirmed"] = json!(true);
    receipt["rollback_confirmed"] = json!(false);
    receipt["activation_receipt_sha256"] = json!("a".repeat(64));

    let mut rollback_receipt = receipt.clone();
    rollback_receipt["rollback_confirmed"] = json!(true);

    let mut bad_receipt = receipt.clone();
    bad_receipt["health_confirmed"] = json!(false);

    let mut rp = create_release_provider(
        &cfg,
        Box::new(StubActorPort {
            responses: std::collections::VecDeque::from([
                Ok(json!({"status": "planned", "plan": plan.clone()})),
                Ok(json!({"status": "deployed", "summary": "ok", "receipt": receipt.clone()})),
                Ok(json!({"status": "deployed", "summary": "reconciled", "receipt": receipt.clone()})),
                Ok(json!({"status": "failed", "summary": "rolled back", "receipt": rollback_receipt})),
                Ok(json!({"status": "deployed", "summary": "bad", "receipt": bad_receipt})),
            ]),
            valid: true,
        }),
    )
    .unwrap();

    let mut job = id.clone();
    job["generation"] = json!(1);
    job["lease_token"] = json!("123e4567-e89b-42d3-a456-426614174009");
    let lease_ok = || -> PublicationResult<()> { Ok(()) };

    assert_eq!(rp.plan(&job, &lease_ok).unwrap()["status"], "planned");
    assert_eq!(
        rp.activate(&job, &plan, &lease_ok).unwrap()["status"],
        "deployed"
    );
    assert_eq!(
        rp.reconcile(&job, None, &lease_ok).unwrap()["status"],
        "deployed"
    );
    assert_eq!(
        rp.rollback(&job, &plan, &lease_ok).unwrap()["status"],
        "failed"
    );
    assert!(rp.activate(&job, &plan, &lease_ok).is_err());
    assert!(rp.activate(&job, &plan, &lease_ok).is_err());

    let mut bad_job = job;
    bad_job["owner_id"] = json!("other");
    assert!(rp.plan(&bad_job, &lease_ok).is_err());
    let _ = sorted_projects(&cfg);
    let _ = owner_uid();
}
