//! Boot registry and factory conformance tests for `forge-studio`.

use crate::boot::memory::{self, MemorySeed, MemoryStudioArtifacts, MemoryStudioStore};
#[cfg(feature = "server")]
use crate::boot::{
    register, register_with_facade, BootError, ARTIFACT_BINDING, GROUP_ID, STORE_BINDING,
};
use crate::boot::{
    register_with, Config, StudioArtifactRequest, StudioArtifactResponse, StudioStoreRequest,
    StudioStoreResponse,
};
use crate::store::BuildRow;
#[cfg(feature = "server")]
use forge_clients::boot::FACADE_BINDING;
#[cfg(feature = "server")]
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::Registry;
#[cfg(feature = "server")]
use forge_core::bootstrap::{PreparedGroup, RegistrationError, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};

fn sample_build(id: &str) -> BuildRow {
    BuildRow {
        build_id: id.into(),
        node_alias: "mc".into(),
        project_alias: "game".into(),
        revision: "abc".into(),
        profile: "web".into(),
        source_recipe: "cook".into(),
        intent_key: "ik-1".into(),
        state: "ready".into(),
        attempts: 1,
        attempt_token: None,
        artifact_digest: None,
        artifact_bytes: Some(128),
        events: Vec::new(),
    }
}

// Conformance Test 1: register() performs zero I/O
#[cfg(feature = "server")]
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("", "/var/lib/forge/studio");
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new(
        "postgresql://forge_studio@127.0.0.1:5432/forge_game",
        "/nonexistent/forge-studio-artifacts",
    );
    let group = register(cfg).expect("register succeeds with zero I/O");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(
        f.artifact.create(),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[cfg(feature = "server")]
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(Config::default()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.studio.conflict", &[ARTIFACT_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: ARTIFACT_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    assert_eq!(conflict.into_parts().0.freeze().unwrap().group_count(), 1);
}

// Conformance Test 3: downstream consumer requiring Studio bindings fails when missing/misordered
#[cfg(feature = "server")]
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.studio.test_consumer",
            &["forge.studio.test_consumer.out"],
            &[STORE_BINDING, ARTIFACT_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing studio bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered studio group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let store = MemoryStudioStore::new();
    store.seed_build(sample_build("b-1"));
    let artifact = MemoryStudioArtifacts::new();
    artifact.seed("b-1", "index.html", b"<html>ok</html>");

    let frozen = Registry::new()
        .register(register_with(Config::default(), store, artifact).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    let store_prov = Singleton::new(f.store.create().unwrap());
    let resp = store_prov
        .acquire()
        .unwrap()
        .execute(StudioStoreRequest::Status {
            node_alias: "mc".into(),
            project_alias: "game".into(),
            build_id: "b-1".into(),
            after_sequence: 0,
        })
        .unwrap();
    assert!(matches!(resp, StudioStoreResponse::Build(Some(b)) if b.state == "ready"));

    let art_prov = Transient::new(f.artifact);
    let html = art_prov
        .acquire()
        .unwrap()
        .execute(StudioArtifactRequest::ReadPreviewFile {
            build_id: "b-1".into(),
            rel_path: "index.html".into(),
        })
        .unwrap();
    assert_eq!(
        html,
        StudioArtifactResponse::Bytes(b"<html>ok</html>".to_vec())
    );

    let mem = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem.group_count(), 1);
}

#[cfg(feature = "server")]
#[test]
fn facade_registration_requires_process_binding_and_runs_over_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessSpyRecorder;

    let missing_proc = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail forge-studio freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let missing_facade = Registry::new()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail forge-studio freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let double = MemoryProcessClient::new();
    double.push_exit(0, b"tar-preview-bytes", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), _studio_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let archive = crate::artifact::read_archive_with_facade(
        &facade,
        std::path::Path::new("/repo"),
        "abc123",
        "dist",
    )
    .unwrap();
    assert_eq!(archive, b"tar-preview-bytes");
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv,
        vec![
            "/usr/bin/git",
            "--no-optional-locks",
            "-C",
            "/repo",
            "archive",
            "--format=tar",
            "abc123",
            "--",
            "dist",
        ]
    );
}
