use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::boot::memory::{
    register as register_memory, FakeCatalog, FakeExternalClient, FakeStoreClient, MemorySeed,
};
use forge_work::boot::{
    build_bridge, register, register_with, BootError, Config, WorkStoreRequest, WorkStoreResponse,
};
use serde_json::json;
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/forge_work_boot.feature");

#[derive(Default)]
struct World {
    freeze_failed: bool,
    project_found: bool,
    task_status: Option<String>,
    bridge_ok: bool,
    register_calls: usize,
    construction_failed: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the work boot group needs upstream store and external bindings",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the work boot group can bind upstream memory doubles after freeze",
            |_, _| Ok(()),
        )
        .given(
            "the work boot module can validate configuration without touching upstream clients",
            |_, _| Ok(()),
        )
        .when("work is staged alone and frozen", |w, _| {
            let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
            let reg = Registry::new()
                .register(register(cfg).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "work is staged after memory doubles and its factories are acquired",
            |w, _| {
                let task_id = Uuid::new_v4();
                let seed = MemorySeed::default();
                seed.store.seed_task(task_id, json!({"status": "queued"}));
                let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
                let frozen = Registry::new()
                    .register(register_memory(seed).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .register(register(cfg).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let (((), up), work_f) = frozen.into_factories();
                let store = up.store.create().map_err(|e| e.to_string())?;
                let external = up.external.create().map_err(|e| e.to_string())?;
                let cat_prov = Transient::new(work_f.catalog);
                w.project_found = cat_prov
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .project("homelab")
                    .is_some();
                let svc_prov = Singleton::new(
                    work_f
                        .service
                        .bind(store, external)
                        .create()
                        .map_err(|e| e.to_string())?,
                );
                let svc = svc_prov.acquire().unwrap();
                if let WorkStoreResponse::Task(v) = svc
                    .store
                    .execute(WorkStoreRequest::GetTask {
                        project_alias: "homelab".into(),
                        task_id,
                    })
                    .map_err(|e| format!("{e:?}"))?
                {
                    w.task_status = v["status"].as_str().map(str::to_string);
                }
                w.bridge_ok = build_bridge().is_ok();
                Ok(())
            },
        )
        .when("work is registered with a failing store double", |w, _| {
            let failing = FakeStoreClient::failing("offline");
            let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
            let group = register_with(cfg, failing.clone(), FakeExternalClient::ready())
                .map_err(|e| e.to_string())?;
            w.register_calls = failing.call_count();
            let frozen = Registry::new()
                .register(group)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), f) = frozen.into_factories();
            w.construction_failed = matches!(f.service.create(), Err(BootError::Construction(_)));
            Ok(())
        })
        .then(
            "freeze fails because upstream bindings are absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then(
            "the catalog resolves the project and the store returns the seeded task",
            |w, _| {
                ensure(w.project_found, "catalog missing homelab")?;
                ensure(
                    w.task_status.as_deref() == Some("queued"),
                    "unexpected task status",
                )?;
                ensure(w.bridge_ok, "work bridge failed to build")
            },
        )
        .then(
            "staging succeeds with zero calls while creation reports a construction error",
            |w, _| {
                ensure(w.register_calls == 0, "register touched store client")?;
                ensure(
                    w.construction_failed,
                    "create did not report construction error",
                )
            },
        )
}

#[test]
fn forge_work_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_work_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 3);
}
