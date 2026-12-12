use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_host::portal_release_actor::boot::memory::{FakeSystem, MemoryProbe};
use forge_host::portal_release_actor::boot::{
    register_with, register_with_facade, Config, ProbeRequest, SystemRequest,
};
use forge_scene::bdd::{ensure, verify, Steps};

const FEATURE: &str = include_str!(
    "../../../../../authoring/forge-scene/features/forge_portal_release_actor_boot.feature"
);

#[derive(Default)]
struct World {
    freeze_failed: bool,
    reloads: usize,
    healthy: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the release actor facade boot group needs the process client binding",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the release actor boot module can wire FakeSystem and MemoryProbe doubles",
            |_, _| Ok(()),
        )
        .when(
            "the facade release actor is staged alone and frozen",
            |w, _| {
                let reg = Registry::new()
                    .register(register_with_facade(Config::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                w.freeze_failed = reg.freeze().is_err();
                Ok(())
            },
        )
        .when(
            "the release actor is registered with memory doubles and runs reload and health probe",
            |w, _| {
                let sys = FakeSystem::new();
                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), sys.clone(), MemoryProbe::default())
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let prov = Singleton::new(f.actor.create().map_err(|e| e.to_string())?);
                let actor = prov.acquire().unwrap();
                actor.system.execute(SystemRequest::Reload)?;
                w.reloads = sys.reload_count();
                let resp = actor
                    .probe
                    .execute(ProbeRequest {
                        host: "127.0.0.1".into(),
                        port: 18080,
                        path: "/health".into(),
                    })
                    .map_err(|e| e.to_string())?;
                w.healthy = resp.healthy;
                Ok(())
            },
        )
        .then(
            "freeze fails because the process client binding is absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then(
            "FakeSystem records the reload and MemoryProbe reports healthy status",
            |w, _| {
                ensure(w.reloads == 1, "reload not recorded")?;
                ensure(w.healthy, "probe not healthy")
            },
        )
}

#[test]
fn forge_portal_release_actor_boot_feature() {
    let report = verify(FEATURE, &steps()).unwrap_or_else(|errors| {
        panic!("forge_portal_release_actor_boot.feature failed:\n{errors}")
    });
    assert_eq!(report.scenarios, 2);
}
