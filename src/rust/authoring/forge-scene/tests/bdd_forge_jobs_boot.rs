use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_jobs::boot::memory::{register as register_memory, MemorySeed};
use forge_jobs::boot::{
    register_worker_group, Config, JobStoreClient, JobStoreRequest, JobStoreResponse,
};
use forge_jobs::{JobStore, Owner, State, Work};
use forge_scene::bdd::{ensure, verify, Steps};
use std::sync::Arc;
use std::time::{Duration, Instant};

const FEATURE: &str = include_str!("../features/forge_jobs_boot.feature");

#[derive(Default)]
struct World {
    freeze_failed: bool,
    computed: Option<u64>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the jobs worker boot group needs a job store binding",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the jobs boot module can wire the worker over MemoryJobStore",
            |_, _| Ok(()),
        )
        .when("the worker group is staged alone and frozen", |w, _| {
            let reg = Registry::new()
                .register(
                    register_worker_group(Config::default().worker).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "a sum job is submitted through the store client and processed by the worker",
            |w, _| {
                let frozen = Registry::new()
                    .register(register_memory(MemorySeed::new(16)).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .register(
                        register_worker_group(Config::default().worker)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let (((), store_f), worker_recipe) = frozen.into_factories();
                let store_prov = Singleton::new(store_f.create().map_err(|e| e.to_string())?);
                let store = Arc::clone(store_prov.acquire().unwrap());
                let client = JobStoreClient::new(Arc::clone(&store));
                let owner = Owner::new("leonardo").map_err(|e| e.to_string())?;
                let receipt = match client
                    .execute(JobStoreRequest::Submit {
                        owner: owner.clone(),
                        key: "sum-10".into(),
                        work: Work::Sum { through: 10 },
                    })
                    .map_err(|e| e.to_string())?
                {
                    JobStoreResponse::Submitted(r) => r,
                    other => return Err(format!("unexpected response: {other:?}")),
                };
                let worker = worker_recipe
                    .bind(Arc::clone(&store))
                    .create()
                    .map_err(|e| e.to_string())?;
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline {
                    if let State::Succeeded { result } = store
                        .status(&owner, receipt.id)
                        .map_err(|e| e.to_string())?
                        .state
                    {
                        w.computed = Some(result);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                worker.shutdown().map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .then(
            "freeze fails because the store binding is absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then(
            "the job reaches succeeded state with the computed total",
            |w, _| ensure(w.computed == Some(55), format!("got {:?}", w.computed)),
        )
}

#[test]
fn forge_jobs_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_jobs_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
