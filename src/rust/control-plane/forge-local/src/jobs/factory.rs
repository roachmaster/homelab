//! Registrar and factory for the bounded local jobs handle.
use super::contract::{JobsConfig, JobsConfigError};
use super::engine::JobsHandle;
use super::program::{
    AllowLocal, CounterProgram, JobProgram, JobsClock, JobsPolicy, MonotonicClock,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use std::{cell::Cell, rc::Rc};

/// Configured dependencies, never a runtime service locator. Clones share the
/// checked creation counter; unrelated factories require distinct base identities.
#[derive(Clone)]
pub struct JobsFactory {
    config: JobsConfig,
    policy: Rc<dyn JobsPolicy>,
    program: Rc<dyn JobProgram>,
    clock: Rc<dyn JobsClock>,
    pub(super) creations: Rc<Cell<u64>>,
}
impl JobsFactory {
    pub fn with_components(
        config: JobsConfig,
        policy: Rc<dyn JobsPolicy>,
        program: Rc<dyn JobProgram>,
        clock: Rc<dyn JobsClock>,
    ) -> Result<Self, JobsConfigError> {
        config.validate()?;
        Ok(Self {
            config,
            policy,
            program,
            clock,
            creations: Rc::new(Cell::new(0)),
        })
    }
}
impl Factory<JobsHandle> for JobsFactory {
    type Error = JobsConfigError;
    fn create(&self) -> Result<JobsHandle, Self::Error> {
        self.config.validate()?;
        let next = self
            .creations
            .get()
            .checked_add(1)
            .ok_or(JobsConfigError("factory creation IDs exhausted"))?;
        self.creations.set(next);
        let mut config = self.config.clone();
        config.incarnation = format!("{}-{next}", config.incarnation);
        Ok(JobsHandle::new(
            config,
            self.policy.clone(),
            self.program.clone(),
            self.clock.clone(),
        ))
    }
}
pub struct JobsFactories {
    pub service: JobsFactory,
}
/// Validate and stage recipes only. No engine or policy/program/clock callback.
pub fn register(config: JobsConfig) -> Result<PreparedGroup<JobsFactories>, JobsConfigError> {
    register_with(
        config,
        Rc::new(AllowLocal),
        Rc::new(CounterProgram),
        Rc::new(MonotonicClock),
    )
}
/// Explicit local policy/program/clock substitution; same bounded counter contract.
pub fn register_with(
    config: JobsConfig,
    policy: Rc<dyn JobsPolicy>,
    program: Rc<dyn JobProgram>,
    clock: Rc<dyn JobsClock>,
) -> Result<PreparedGroup<JobsFactories>, JobsConfigError> {
    let service = JobsFactory::with_components(config, policy, program, clock)?;
    Ok(PreparedGroup::new(
        "local.jobs",
        &["jobs.service"],
        &[],
        JobsFactories { service },
    )
    .expect("fixed jobs group identifiers are valid"))
}
forge_macros::render_template!(
    "control-plane/forge-local/resources/jobs_commands.yaml",
    "kernel/forge-core/templates/command_catalog.tmpl",
    "kernel/forge-core/resources/command_catalog.schema.yaml",
);
