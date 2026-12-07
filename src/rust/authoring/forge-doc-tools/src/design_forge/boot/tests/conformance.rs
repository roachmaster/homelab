//! Boot registry and factory conformance tests for `forge-design-forge`.

use crate::design_forge::boot::memory::{self, MemoryFsClient, MemoryLlmClient, MemorySeed};
use crate::design_forge::boot::{register_with, BootError, Config, GROUP_ID, SERVICE_BINDING};
use crate::design_forge::ports::{FsRequest, FsResponse};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::path::PathBuf;

// Conformance Test 1: register_with() validates purely with zero I/O
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config {
        api_url: "ftp://invalid".into(),
        ..Config::default()
    };
    assert!(matches!(
        register_with(bad, MemoryFsClient::new(), MemoryLlmClient::default()),
        Err(BootError::Configuration(_))
    ));

    let dead = Config {
        api_url: "http://127.0.0.1:1/v1/chat/completions".into(),
        ..Config::default()
    };
    let group = register_with(dead, MemoryFsClient::new(), MemoryLlmClient::default())
        .expect("register succeeds without connecting");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    let fs = f.fs.create().unwrap();
    assert!(fs
        .execute(FsRequest::ReadText(PathBuf::from("/missing.md")))
        .is_err());
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(
            register_with(
                Config::default(),
                MemoryFsClient::new(),
                MemoryLlmClient::default(),
            )
            .unwrap(),
        )
        .unwrap();
    let dup = reg
        .register(
            register_with(
                Config::default(),
                MemoryFsClient::new(),
                MemoryLlmClient::default(),
            )
            .unwrap(),
        )
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.design_forge.conflict", &[SERVICE_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: SERVICE_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: downstream consumer requiring design-forge bindings fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.design_forge.test_consumer",
            &["forge.design_forge.test_consumer.out"],
            &[SERVICE_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing service binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(
            register_with(
                Config::default(),
                MemoryFsClient::new(),
                MemoryLlmClient::default(),
            )
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .expect_err("misordered design-forge group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let fs = MemoryFsClient::new();
    fs.seed("/design/card.md", "# Card\n");
    let llm = MemoryLlmClient::returning("pub fn ok() {}");

    let frozen = Registry::new()
        .register(register_with(Config::default(), fs, llm).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    let fs_prov = Singleton::new(f.fs.create().unwrap());
    let text = fs_prov
        .acquire()
        .unwrap()
        .execute(FsRequest::ReadText(PathBuf::from("/design/card.md")))
        .unwrap();
    assert_eq!(text, FsResponse::Text("# Card\n".into()));

    let svc_prov = Singleton::new(f.service.create().unwrap());
    let _svc = svc_prov.acquire().unwrap();

    let mem_frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem_frozen.group_count(), 1);
}
