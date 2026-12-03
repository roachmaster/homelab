//! Boot registry and factory conformance tests for `forge-jobs`.

use super::*;
use crate::boot::memory::{MemoryJobStore, MemorySeed};
use crate::State;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("", 10);
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new("/nonexistent/forge-jobs-boot-test", 16);
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    assert!(matches!(
        factories.store.create(),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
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
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(PreparedGroup::new("forge.jobs.conflict", &[STORE_BINDING], &[], ()).unwrap())
        .expect_err("conflicting store binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: STORE_BINDING.into(),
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

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let worker_cfg = Config::default().worker;
    let missing = Registry::new()
        .register(register_worker_group(worker_cfg).unwrap())
        .unwrap()
        .freeze()
        .expect_err("worker without store fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, binding }
            if group == WORKER_GROUP_ID && binding == STORE_BINDING
    ));

    let misordered = Registry::new()
        .register(register_worker_group(worker_cfg).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered store group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == WORKER_GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over MemoryJobStore
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let seed = MemorySeed::new(32);
    let worker_cfg = Config::default().worker;
    let frozen = Registry::new()
        .register(memory::register(seed).unwrap())
        .unwrap()
        .register(register_worker_group(worker_cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), mem_store_f), worker_recipe) = frozen.into_factories();
    let store_provider = Singleton::new(mem_store_f.create().unwrap());
    let store = Arc::clone(store_provider.acquire().unwrap());
    let client = JobStoreClient::new(Arc::clone(&store));

    let owner = Owner::new("leonardo").unwrap();
    let receipt = match client
        .execute(JobStoreRequest::Submit {
            owner: owner.clone(),
            key: "job-1".into(),
            work: Work::Sum { through: 10 },
        })
        .unwrap()
    {
        JobStoreResponse::Submitted(r) => r,
        other => panic!("unexpected response: {other:?}"),
    };

    let worker_provider = Transient::new(worker_recipe.bind(Arc::clone(&store)));
    let worker = worker_provider.acquire().unwrap().into_inner();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let status = store.status(&owner, receipt.id).unwrap();
        if let State::Succeeded { result } = status.state {
            assert_eq!(result, 55);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "worker timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    worker.shutdown().unwrap();

    // Also verify register_with uniform Factory<T> bundle.
    let mem = Arc::new(MemoryJobStore::new(16));
    let single = Registry::new()
        .register(register_with(Config::default(), mem).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), gf) = single.into_factories();
    let io_client = Singleton::new(gf.store.create().unwrap());
    assert!(matches!(
        io_client
            .acquire()
            .unwrap()
            .execute(JobStoreRequest::Submit {
                owner,
                key: "job-2".into(),
                work: Work::Sum { through: 4 },
            })
            .unwrap(),
        JobStoreResponse::Submitted(_)
    ));
}
