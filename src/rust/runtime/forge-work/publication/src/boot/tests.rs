//! Boot registry and factory conformance tests for `forge_work::publication`.

use super::*;
use crate::publication::boot::memory::{
    FakeStore, MemoryArtifactSource, MemoryPublicationFs, MemorySeed, StubExec,
};
use crate::publication::jenkins_observer::ObserverExecute;
use crate::publication::verifier_parity::VerifierAstPort;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};
use serde_json::json;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad_cfg = Config::new("relative/not-absolute");
    assert!(matches!(
        register(bad_cfg),
        Err(BootError::Configuration(_))
    ));

    let nonexistent = PathBuf::from("/nonexistent/forge-work-publication-boot-test");
    let group = register(Config::new(&nonexistent))
        .expect("register must succeed without touching filesystem");
    let frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap();
    let (((), _up), factories) = frozen.into_factories();
    let err = factories
        .fs
        .create()
        .expect_err("create must fail on nonexistent state_root");
    assert!(matches!(err, BootError::Construction(_)));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap();

    let dup_group = reg
        .register(register(Config::default()).unwrap())
        .expect_err("duplicate group must be rejected");
    assert_eq!(
        dup_group.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup_group.original().group_count(), 2);

    let reg = dup_group.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new(
                "forge.work_publication.conflict",
                &[OBSERVER_EXEC_BINDING],
                &[],
                (),
            )
            .unwrap(),
        )
        .expect_err("conflicting binding must be rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: OBSERVER_EXEC_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    assert_eq!(conflict.original().group_count(), 2);
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 2);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let missing = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing upstream bindings must fail at freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
    ));

    let misordered = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered upstream group must fail at freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let exec = StubExec::ok(0, br#"{"ok":true}"#, b"");
    let fs = MemoryPublicationFs::new();
    fs.seed_file("/var/lib/forge/publication/secret.json", b"{\"k\":1}");
    fs.seed_artifacts(
        "/var/lib/forge/publication/repo",
        MemoryArtifactSource::new(
            vec![("README.md".into(), "100644".into(), b"hello".to_vec())],
            SourceLimits::default(),
        )
        .unwrap(),
    );
    let store = FakeStore::new();
    store.push_merge_job(json!({"job_id": "m-1"}));
    store.push_delivery_job(json!({"job_id": "d-1", "transport_scope_id": "wf-1"}));

    let seed = MemorySeed {
        exec: exec.clone(),
        fs: fs.clone(),
        store: store.clone(),
    };
    let frozen = Registry::new()
        .register(memory::register(seed).unwrap())
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();

    let (((), up), pub_factories) = frozen.into_factories();
    let exec_client = up.process_exec.create().unwrap();
    let store_handle = up.store.create().unwrap();
    let fs_client = up.fs.create().unwrap();

    let observer_provider = Singleton::new(
        pub_factories
            .observer_exec
            .bind(exec_client.clone())
            .create()
            .unwrap(),
    );
    let observer_out = observer_provider
        .acquire()
        .unwrap()
        .execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0)
        .unwrap();
    assert_eq!(observer_out, br#"{"ok":true}"#);

    let ast_provider = Transient::new(pub_factories.ast_port);
    let parsed = ast_provider.acquire().unwrap().parse(b"pass\n").unwrap();
    assert_eq!(parsed["_type"], "Module");

    let delivery_provider = Singleton::new(
        pub_factories
            .delivery
            .bind(store_handle.clone(), fs_client.clone())
            .create()
            .unwrap(),
    );
    let delivery = delivery_provider.acquire().unwrap();
    assert!(delivery.store.delivery_available("owner").unwrap());
    let resp = delivery
        .fs
        .execute(PublicationFsRequest::WriteDurableJson {
            path: PathBuf::from("/var/lib/forge/publication/receipt.json"),
            value: json!({"status": "ok"}),
            group: None,
            mode: 0o600,
        })
        .unwrap();
    assert!(matches!(resp, PublicationFsResponse::Written));

    let merge_provider = Transient::new(pub_factories.merge.bind(store_handle, exec_client));
    let merge_handle = merge_provider.acquire().unwrap();
    let claimed = merge_handle.store.merge_claim("w-1").unwrap().unwrap();
    assert_eq!(claimed["job_id"], "m-1");

    // Also verify single-crate register_with exposes uniform Factory<T> fields.
    let store_arc = Arc::new(FakeStore::new());
    let single_frozen = Registry::new()
        .register(register_with(Config::default(), exec, fs, store_arc.clone(), store_arc).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), generic) = single_frozen.into_factories();
    let obs_transient = Transient::new(generic.observer_exec);
    assert_eq!(
        obs_transient
            .acquire()
            .unwrap()
            .execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0)
            .unwrap(),
        br#"{"ok":true}"#
    );
    let fs_singleton = Singleton::new(generic.fs.create().unwrap());
    assert!(matches!(
        fs_singleton
            .acquire()
            .unwrap()
            .execute(PublicationFsRequest::ReadPrivate {
                path: PathBuf::from("/var/lib/forge/publication/secret.json"),
                maximum: 1024,
                owner: None,
            })
            .unwrap(),
        PublicationFsResponse::Bytes(_)
    ));
}

#[test]
fn facade_registration_requires_process_binding_and_runs_over_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessSpyRecorder;

    let missing_facade = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail publication freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let missing_proc = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail publication freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let double = MemoryProcessClient::new();
    double.push_exit(0, b"pub-facade-ok\n", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((((), _up), facade_factory), _pub_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let mut exec = facade_command_executor(facade);
    let out = exec
        .execute(
            &["/usr/bin/git".into(), "status".into()],
            &[],
            None,
            None,
            10.0,
        )
        .unwrap();
    assert_eq!(out, b"pub-facade-ok\n");
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv,
        vec!["/usr/bin/git", "status"]
    );
}
