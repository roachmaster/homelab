use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_usage::boot::memory::{
    register as register_memory, FakeUsageRpc, FakeUsageStore, MemorySeed, MemoryUsageFs,
};
use forge_usage::boot::{register, Config, UsageStoreRequest, UsageStoreResponse};
use serde_json::json;

const FEATURE: &str = include_str!("../features/forge_usage_boot.feature");

#[derive(Default)]
struct World {
    freeze_failed: bool,
    remaining: Option<i64>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the usage boot group needs an upstream usage store binding",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the usage boot group can bind memory store and RPC doubles after freeze",
            |_, _| Ok(()),
        )
        .when("usage is staged alone and frozen", |w, _| {
            let reg = Registry::new()
                .register(register(Config::default()).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "usage is staged after memory doubles and runs a collection pass",
            |w, _| {
                let store = FakeUsageStore::new();
                let seed = MemorySeed {
                    store: store.clone(),
                    rpc: FakeUsageRpc::returning(json!({"remaining_percent": 75})),
                    fs: MemoryUsageFs::new(),
                };
                let frozen = Registry::new()
                    .register(register_memory(seed).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .register(register(Config::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let (((), up), usage_f) = frozen.into_factories();
                let collector = Singleton::new(
                    usage_f
                        .collector
                        .bind(
                            up.store.create().map_err(|e| e.to_string())?,
                            up.rpc.create().map_err(|e| e.to_string())?,
                        )
                        .create()
                        .map_err(|e| e.to_string())?,
                );
                collector
                    .acquire()
                    .unwrap()
                    .collect_once("codex", "default")
                    .map_err(|e| e.to_string())?;
                if let UsageStoreResponse::Snapshot(Some(v)) = store
                    .execute(UsageStoreRequest::LatestSnapshot {
                        provider: "codex".into(),
                    })
                    .map_err(|e| e.to_string())?
                {
                    w.remaining = v["remaining_percent"].as_i64();
                }
                Ok(())
            },
        )
        .then(
            "freeze fails because the store binding is absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then(
            "the collected snapshot is stored and readable in memory",
            |w, _| ensure(w.remaining == Some(75), format!("got {:?}", w.remaining)),
        )
}

#[test]
fn forge_usage_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_usage_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
