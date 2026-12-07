use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_host::services::boot::memory::MemoryServiceClient;
use forge_host::services::boot::{
    register, register_with, BootError, Config, ServiceRequest, ServiceResponse,
};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;

const FEATURE: &str =
    include_str!("../../../../../authoring/forge-scene/features/forge_services_boot.feature");

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    active_state: Option<String>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the services boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the services boot module can wire an in-memory manager double",
            |_, _| Ok(()),
        )
        .when(
            "services is staged with a nonexistent unit directory",
            |w, _| {
                let cfg = Config::new("/nonexistent/bdd-services-units", "/etc/services.yaml");
                let group = register(cfg).map_err(|e| e.to_string())?;
                w.register_ok = true;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                w.construction_failed =
                    matches!(f.manager.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "services is registered with a memory double and queries a unit status",
            |w, _| {
                let mem = MemoryServiceClient::new();
                mem.seed_status(
                    "forge-runner.service",
                    BTreeMap::from([("ActiveState".into(), "active".into())]),
                );
                let frozen = Registry::new()
                    .register(register_with(Config::default(), mem).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let prov = Singleton::new(f.manager.create().map_err(|e| e.to_string())?);
                if let ServiceResponse::Properties(props) = prov
                    .acquire()
                    .unwrap()
                    .execute(ServiceRequest::Status {
                        unit: "forge-runner.service".into(),
                    })
                    .map_err(|e| e.to_string())?
                {
                    w.active_state = props.get("ActiveState").cloned();
                }
                Ok(())
            },
        )
        .then(
            "staging succeeds while manager factory creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then("the active unit properties are returned", |w, _| {
            ensure(
                w.active_state.as_deref() == Some("active"),
                format!("got {:?}", w.active_state),
            )
        })
}

#[test]
fn forge_services_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_services_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
