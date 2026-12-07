//! Cross-crate in-memory L4 composition root for `forge-host::boot`.
//!
//! Swaps `forge_postgres::boot::register` for `forge_postgres::boot::memory::register`
//! while keeping every downstream capability crate's real `boot::register(...)`
//! unchanged, proving the entire 7-crate binding graph freezes cleanly with zero
//! PostgreSQL, Jenkins, disk, or subprocess I/O.

use crate::boot::{register, BootError, Config, DaemonPlan};
use forge_ci_common::boot as jenkins_boot;
use forge_ci_common::{Config as JenkinsClientConfig, Credentials};
use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, Singleton};
use forge_postgres::boot::memory::{
    register as register_pg_memory, MemoryProofFs, MemorySeed as PgMemorySeed,
};
use forge_usage::boot as usage_boot;
use forge_work::boot as work_boot;
use forge_work::boot::memory::FakeCatalog;
use forge_work::publication::boot as publication_boot;
use forge_work::worker::boot as worker_boot;
use forge_work::WorkCatalog;

/// Construct a valid pure `Config` suitable for in-memory L4 composition tests.
pub fn sample_config(owner: &str) -> Config {
    Config {
        owner: owner.to_string(),
        postgres: forge_postgres::boot::Config::new(owner),
        work: work_boot::Config::new(vec![FakeCatalog::sample_project("homelab")]),
        worker: worker_boot::Config::default(),
        publication: publication_boot::Config::default(),
        jenkins: jenkins_boot::Config::new(
            JenkinsClientConfig::new("http://127.0.0.1:18084").expect("valid loopback url"),
            Credentials::new("jenkins-bot", "test-token").expect("valid credentials"),
        ),
        usage: usage_boot::Config::default(),
    }
}

/// Seed state for in-memory L4 host composition.
#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub proof_fs: MemoryProofFs,
}

/// Fully frozen 7-crate in-memory host assembly output.
pub struct InMemoryHost {
    pub frozen_group_count: usize,
    pub proof_fs: Singleton<MemoryProofFs>,
    pub work_catalog: Singleton<WorkCatalog>,
    pub coding_worker_plan: DaemonPlan,
    pub runner_plan: DaemonPlan,
    pub publication_worker_plan: DaemonPlan,
    pub external_delivery_plan: DaemonPlan,
    pub gpu_worker_plan: DaemonPlan,
}

/// Stage all 7 crates (`postgres::memory -> usage -> jenkins -> work ->
/// work-worker -> work-publication -> host`), freeze, and construct in-memory
/// providers with zero OS or database I/O.
pub fn assemble_in_memory(config: Config, seed: MemorySeed) -> Result<InMemoryHost, BootError> {
    config.validate()?;
    let host_group = register(&config)?;
    let frozen = Registry::new()
        .register(
            register_pg_memory(PgMemorySeed {
                fs: seed.proof_fs,
                ..Default::default()
            })
            .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            usage_boot::register(config.usage)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            jenkins_boot::register(config.jenkins)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            work_boot::register(config.work)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            worker_boot::register(config.worker)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            publication_boot::register(config.publication)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(host_group)
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .freeze()
        .map_err(|err| BootError::Validation(err.reason().clone()))?;

    let frozen_group_count = frozen.group_count();
    let ((((((((), pg_mem), _usage), _jenkins), work), _worker), _publication), host) =
        frozen.into_factories();
    let proof_fs = Singleton::new(
        pg_mem
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let work_catalog = Singleton::new(
        work.catalog
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    Ok(InMemoryHost {
        frozen_group_count,
        proof_fs,
        work_catalog,
        coding_worker_plan: host.coding_worker.create()?,
        runner_plan: host.runner.create()?,
        publication_worker_plan: host.publication_worker.create()?,
        external_delivery_plan: host.external_delivery.create()?,
        gpu_worker_plan: host.gpu_worker.create()?,
    })
}
