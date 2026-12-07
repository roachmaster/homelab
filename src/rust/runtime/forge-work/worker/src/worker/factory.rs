use crate::worker::config::WorkerConfig;
use crate::worker::error::WorkerError;
use crate::worker::ports_runtime::{RunnerPort, SupervisorPort, WorkspacePort};
use crate::worker::ports_worker::{
    CooldownPort, ExternalContextPort, PeerContextPort, PeerReviewValidatorPort, ReviewContextPort,
    UsageCollectorPort, UsageNormalizerPort,
};
use crate::worker::runner::StopFlag;
use std::sync::Arc;

use super::*;

/// Factory type aliases: the selected implementations the host
/// substitutes at the composition root.
pub type StoreFactory = Box<dyn Fn(&WorkerConfig) -> Result<StoreHandles, WorkerError>>;
pub type WorkDeliveryFactory =
    Box<dyn Fn(&WorkerConfig) -> Result<Box<dyn WorkDeliveryPort>, WorkerError>>;
pub type RunnerFactory =
    Box<dyn Fn(&WorkerConfig, Box<dyn SupervisorPort>) -> Result<Box<dyn RunnerPort>, WorkerError>>;
pub type WorkspaceFactory =
    Box<dyn Fn(&WorkerConfig) -> Result<Box<dyn WorkspacePort>, WorkerError>>;
pub type SupervisorFactory =
    Box<dyn Fn(&WorkerConfig) -> Result<Box<dyn SupervisorPort>, WorkerError>>;
pub type SessionFactory =
    Box<dyn Fn(&WorkerConfig) -> Box<dyn crate::worker::ports_runtime::SessionPort>>;
pub type CollectorFactory =
    Box<dyn Fn(&WorkerConfig) -> Result<Option<Box<dyn UsageCollectorPort>>, WorkerError>>;
pub type CooldownFactory = Box<dyn Fn(&WorkerConfig) -> Result<Box<dyn CooldownPort>, WorkerError>>;
pub type ReviewContextFactory = Box<dyn Fn(&WorkerConfig) -> Option<Box<dyn ReviewContextPort>>>;
pub type PeerContextFactory = Box<dyn Fn(&WorkerConfig) -> Option<Box<dyn PeerContextPort>>>;
pub type ExternalContextFactory =
    Box<dyn Fn(&WorkerConfig) -> Option<Box<dyn ExternalContextPort>>>;

/// Effect-free selection; create() validates then acquires ready
/// ports (CodingWorkerFactory). A None factory field selects the
/// default implementation, mirroring the Python keyword defaults.
pub struct CodingWorkerFactory {
    pub config: WorkerConfig,
    pub store_factory: StoreFactory,
    pub delivery_factory: Option<WorkDeliveryFactory>,
    pub runner_factory: Option<RunnerFactory>,
    pub workspace_factory: Option<WorkspaceFactory>,
    pub supervisor_factory: Option<SupervisorFactory>,
    pub session_factory: Option<SessionFactory>,
    pub codex_session_factory: Option<SessionFactory>,
    pub collector_factory: Option<CollectorFactory>,
    pub cooldown_factory: Option<CooldownFactory>,
    pub review_context_factory: Option<ReviewContextFactory>,
    pub peer_context_factory: Option<PeerContextFactory>,
    pub external_context_factory: Option<ExternalContextFactory>,
    pub usage_normalizer: Option<Arc<dyn UsageNormalizerPort>>,
    pub verdict_validator: Option<Arc<dyn PeerReviewValidatorPort>>,
    pub clock: ClockFn,
    pub stop: StopFlag,
}

impl CodingWorkerFactory {
    pub fn new(
        config: WorkerConfig,
        store_factory: StoreFactory,
    ) -> Result<CodingWorkerFactory, WorkerError> {
        let config = crate::worker::config::validated_copy(&config)
            .map_err(|error| WorkerError::Protocol(error.to_string()))?;
        Ok(CodingWorkerFactory {
            config,
            store_factory,
            delivery_factory: None,
            runner_factory: None,
            workspace_factory: None,
            supervisor_factory: None,
            session_factory: None,
            codex_session_factory: None,
            collector_factory: None,
            cooldown_factory: None,
            review_context_factory: None,
            peer_context_factory: None,
            external_context_factory: None,
            usage_normalizer: None,
            verdict_validator: None,
            clock: monotonic_clock(),
            stop: StopFlag::new(),
        })
    }

    pub(super) fn supervisor(&self) -> Result<Box<dyn SupervisorPort>, WorkerError> {
        if let Some(factory) = &self.supervisor_factory {
            return factory(&self.config);
        }
        let caches = crate::worker::consumer_cache::configured_consumer_caches(&self.config)?;
        Ok(Box::new(crate::worker::supervisor::SystemdSupervisor::new(
            self.config.clone(),
            Box::new(crate::worker::ports_runtime::SystemCommandPort),
            Some(Box::new(caches)),
        )))
    }

    pub(super) fn runner(
        &self,
        supervisor: Box<dyn SupervisorPort>,
    ) -> Result<Box<dyn RunnerPort>, WorkerError> {
        if let Some(factory) = &self.runner_factory {
            return factory(&self.config, supervisor);
        }
        let sessions = if self.config.binary("antigravity").is_some() {
            Some(match &self.session_factory {
                Some(factory) => factory(&self.config),
                None => Box::new(crate::worker::sessions::AntigravitySessionProvider::new(
                    self.config.clone(),
                )) as Box<dyn crate::worker::ports_runtime::SessionPort>,
            })
        } else {
            None
        };
        let codex_sessions = if self.config.binary("codex").is_some() {
            Some(match &self.codex_session_factory {
                Some(factory) => factory(&self.config),
                None => Box::new(crate::worker::sessions::CodexSessionProvider::new(
                    self.config.clone(),
                )) as Box<dyn crate::worker::ports_runtime::SessionPort>,
            })
        } else {
            None
        };
        let grok_transport_factory: Option<Box<dyn crate::worker::grok_acp::GrokTransportFactory>> =
            crate::worker::grok_acp::selected_factory(&self.config)
                .map_err(WorkerError::Protocol)?
                .map(|factory| {
                    Box::new(factory) as Box<dyn crate::worker::grok_acp::GrokTransportFactory>
                });
        Ok(Box::new(crate::worker::runner::CommandRunnerProvider::new(
            self.config.clone(),
            supervisor,
            sessions,
            codex_sessions,
            Some(Box::new(crate::worker::runner::LogDiagnosticReporter)),
            grok_transport_factory,
            Box::new(crate::worker::ports_runtime::CommandGitRunner::default()),
        )?))
    }

    pub fn create(&self) -> Result<CodingWorker, WorkerError> {
        let config = &self.config;
        let handles = (self.store_factory)(config)?;
        let delivery = self
            .delivery_factory
            .as_ref()
            .map(|factory| factory(config))
            .transpose()?;
        let supervisor_worker = self.supervisor()?;
        let supervisor_runner = self.supervisor()?;
        let mut workspaces: Box<dyn WorkspacePort> = match &self.workspace_factory {
            Some(factory) => factory(config)?,
            None => Box::new(crate::worker::workspace_provider::WorkspaceProvider::new(
                config.clone(),
                Box::new(crate::worker::ports_runtime::CommandGitRunner::default()),
                None,
                None,
            )),
        };
        let mut runner = self.runner(supervisor_runner)?;
        let mut cooldowns: Box<dyn CooldownPort> = match &self.cooldown_factory {
            Some(factory) => factory(config)?,
            None => Box::new(crate::worker::ports_worker::NullCooldown::new(config)),
        };
        // Acquire the selected private root before another port
        // creates its children under it.
        cooldowns.prepare()?;
        workspaces.prepare()?;
        runner.prepare()?;
        let collector = match &self.collector_factory {
            Some(factory) => factory(config)?,
            None => None,
        };
        let review_contexts = self
            .review_context_factory
            .as_ref()
            .and_then(|factory| factory(config));
        let peer_contexts = self
            .peer_context_factory
            .as_ref()
            .and_then(|factory| factory(config));
        let external_contexts = if config.external_reviews {
            self.external_context_factory
                .as_ref()
                .and_then(|factory| factory(config))
        } else {
            None
        };
        let mut worker = CodingWorker::new(
            config.clone(),
            handles,
            runner,
            workspaces,
            supervisor_worker,
            Box::new(crate::worker::ports_runtime::CommandGitRunner::default()),
            collector,
            cooldowns,
            self.usage_normalizer.clone(),
            review_contexts,
            peer_contexts,
            external_contexts,
            self.verdict_validator.clone(),
            self.clock.clone(),
            self.stop.clone(),
        );
        worker.delivery = delivery;
        Ok(worker)
    }
}
