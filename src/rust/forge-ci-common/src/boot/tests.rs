//! Boot registry and factory conformance tests for `forge-ci-common`.

use super::*;
use crate::boot::memory::{MemoryJenkinsFs, MemorySeed, StubConnection, StubTransport};
use crate::Request;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};

fn sample_config() -> Config {
    Config::new(
        ClientConfig::new("http://127.0.0.1:18084").unwrap(),
        Credentials::new("jenkins-bot", "secret-token").unwrap(),
    )
}

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let mut bad_cfg = sample_config();
    bad_cfg.emitter_host = "example.com".into();
    assert!(matches!(
        register(bad_cfg),
        Err(BootError::Configuration(_))
    ));

    let cfg = sample_config().with_config_path("/nonexistent/forge-ci-common-config.json");
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    let err = factories
        .provisioning
        .create()
        .expect_err("create fails on missing config_path");
    assert!(matches!(err, BootError::Construction(_)));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register(sample_config()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(sample_config()).unwrap())
        .expect_err("duplicate jenkins group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(PreparedGroup::new("forge.jenkins.conflict", &[CLIENT_BINDING], &[], ()).unwrap())
        .expect_err("binding conflict rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: CLIENT_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    assert_eq!(conflict.original().group_count(), 1);
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let cfg = sample_config().with_store_required(true);
    let missing = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing store binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, binding }
            if group == GROUP_ID && binding == STORE_BINDING
    ));

    let misordered = Registry::new()
        .register(register(cfg).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered store group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let transport = StubTransport::json(
        200,
        r#"{"useSecurity":true,"numExecutors":2}"#,
        Some("2.492"),
    );
    let emitter = StubConnection::ok(200, b"{\"accepted\":true}");
    let fs = MemoryJenkinsFs::new();
    fs.seed("/etc/forge/jenkins.json", b"{\"owner\":\"leonardo\"}");

    let frozen = Registry::new()
        .register(register_with(sample_config(), transport, emitter, fs).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();

    let client_provider = Singleton::new(factories.client.create().unwrap());
    let resp = client_provider
        .acquire()
        .unwrap()
        .execute(Request::Controller)
        .unwrap();
    assert!(matches!(resp, crate::Response::Controller(info) if info.num_executors == 2));

    let emitter_provider = Transient::new(factories.emitter);
    let post = emitter_provider
        .acquire()
        .unwrap()
        .execute(DispatchIoRequest {
            path: "/v1/dispatch".into(),
            body: b"{}".to_vec(),
            headers: vec![],
        })
        .unwrap();
    assert_eq!(post.status, 200);

    let fs_provider = Singleton::new(factories.provisioning.create().unwrap());
    let bytes = fs_provider
        .acquire()
        .unwrap()
        .execute(JenkinsFsRequest::ReadFile(PathBuf::from(
            "/etc/forge/jenkins.json",
        )))
        .unwrap();
    assert!(matches!(bytes, JenkinsFsResponse::Bytes(b) if !b.is_empty()));
}

#[cfg(feature = "provisioning")]
#[test]
fn provisioning_facade_registration_requires_process_binding_and_freezes() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;

    let missing_facade = Registry::new()
        .register(register_provisioning_with_facade(sample_config()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail provisioning freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let missing_proc = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_provisioning_with_facade(sample_config()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail provisioning freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let cfg = FacadeConfig::empty().with_process(CoreMode::memory(MemoryProcessClient::default()));
    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_provisioning_with_facade(sample_config()).unwrap())
        .unwrap()
        .freeze()
        .expect("enabled process core satisfies provisioning facade freeze");
    assert_eq!(frozen.group_count(), 2);
}
