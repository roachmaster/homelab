use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use forge_host::boot::memory::{assemble_in_memory, sample_config, MemorySeed};
use forge_host::boot::{register, DaemonKind};
use forge_scene::bdd::{ensure, verify, Steps};

const FEATURE: &str =
    include_str!("../../../../../authoring/forge-scene/features/forge_host_boot.feature");

#[derive(Default)]
struct World {
    freeze_failed: bool,
    group_count: usize,
    catalog_ok: bool,
    all_daemons_ok: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the host boot group needs upstream storage, work, worker, publication, Jenkins, and usage bindings",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the host composition root can compose all seven crates over PostgreSQL memory doubles",
            |_, _| Ok(()),
        )
        .when("host is staged alone and frozen", |w, _| {
            let cfg = sample_config("leonardo");
            let reg = Registry::new()
                .register(register(&cfg).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "host assembles the full workspace graph with memory storage doubles",
            |w, _| {
                let host = assemble_in_memory(sample_config("leonardo"), MemorySeed::default())
                    .map_err(|e| e.to_string())?;
                w.group_count = host.frozen_group_count;
                w.catalog_ok = host
                    .work_catalog
                    .acquire()
                    .unwrap()
                    .project("homelab")
                    .is_some();
                w.all_daemons_ok = host.coding_worker_plan.daemon == DaemonKind::CodingWorker
                    && host.runner_plan.daemon == DaemonKind::Runner
                    && host.publication_worker_plan.daemon == DaemonKind::PublicationWorker
                    && host.external_delivery_plan.daemon == DaemonKind::ExternalDelivery
                    && host.gpu_worker_plan.daemon == DaemonKind::GpuWorker;
                Ok(())
            },
        )
        .then(
            "freeze fails because upstream capability bindings are absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then(
            "all seven groups freeze and every daemon plan and catalog resolves cleanly",
            |w, _| {
                ensure(w.group_count == 7, format!("got {} groups", w.group_count))?;
                ensure(w.catalog_ok, "work catalog missing homelab")?;
                ensure(w.all_daemons_ok, "one or more daemon plans mismatched")
            },
        )
}

#[test]
fn forge_host_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_host_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
