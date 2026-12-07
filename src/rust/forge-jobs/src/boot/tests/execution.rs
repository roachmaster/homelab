//! Register-freeze-create-execute conformance tests for `forge-jobs::boot`.

use super::super::*;
use crate::boot::memory::{MemoryJobStore, MemorySeed};
use crate::State;
use forge_core::bootstrap::Registry;
use forge_core::provider::{InstanceProvider, Singleton, Transient};
use std::time::Duration;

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
