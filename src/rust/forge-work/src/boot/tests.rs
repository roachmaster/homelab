//! Boot registry and factory conformance tests for `forge-work`.

use super::*;
use crate::boot::memory::{FakeCatalog, FakeExternalClient, FakeStoreClient, MemorySeed};
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};
use serde_json::json;

// Conformance Test 1: register() performs zero I/O (failing client passes register, fails at create)
#[test]
fn conformance_register_performs_zero_io() {
    let dup_cfg = Config::new(vec![
        FakeCatalog::sample_project("homelab"),
        FakeCatalog::sample_project("homelab"),
    ]);
    assert!(matches!(
        register(dup_cfg),
        Err(BootError::Configuration(_))
    ));

    let failing_store = FakeStoreClient::failing("dead endpoint");
    let group = register_with(
        Config::new(vec![FakeCatalog::sample_project("homelab")]),
        failing_store.clone(),
        FakeExternalClient::ready(),
    )
    .expect("register_with must not call store client");
    assert_eq!(failing_store.call_count(), 0);

    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    let err = factories
        .service
        .create()
        .expect_err("create must fail when upstream store ping fails");
    assert!(matches!(err, BootError::Construction(_)));
    assert_eq!(failing_store.call_count(), 1);
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
    let reg = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(register(cfg.clone()).unwrap())
        .unwrap();

    let dup = reg
        .register(register(cfg).unwrap())
        .expect_err("duplicate work group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 2);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(PreparedGroup::new("forge.work.conflict", &[SERVICE_BINDING], &[], ()).unwrap())
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: SERVICE_BINDING.into(),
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
    let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
    let missing = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing store/external bindings must fail freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
    ));

    let misordered = Registry::new()
        .register(register(cfg).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered upstream group must fail freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let task_id = Uuid::new_v4();
    let seed = MemorySeed::default();
    seed.store.seed_task(
        task_id,
        json!({"task_id": task_id.to_string(), "status": "queued"}),
    );

    let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
    let frozen = Registry::new()
        .register(memory::register(seed).unwrap())
        .unwrap()
        .register(register(cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();

    let (((), up), work_factories) = frozen.into_factories();
    let store = up.store.create().unwrap();
    let external = up.external.create().unwrap();

    let catalog_provider = Transient::new(work_factories.catalog);
    let catalog = catalog_provider.acquire().unwrap();
    assert!(catalog.project("homelab").is_some());

    let service_provider = Singleton::new(
        work_factories
            .service
            .bind(store, external)
            .create()
            .unwrap(),
    );
    let service = service_provider.acquire().unwrap();
    let resp = service
        .store
        .execute(WorkStoreRequest::GetTask {
            project_alias: "homelab".into(),
            task_id,
        })
        .unwrap();
    assert!(matches!(resp, WorkStoreResponse::Task(v) if v["status"] == "queued"));
    assert!(build_bridge().is_ok());
}
