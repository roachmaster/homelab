//! Host composition for the workflow coordinator (work_workflow.py's
//! WorkflowStoreFactory and WorkflowCoordinatorFactory).
//!
//! Python's store factory builds the store, then creates each
//! sub-port from the store itself (ReviewerCorrectionFactory(flow),
//! ExecutionPolicyFactory(flow), ...) and assigns it, checking the
//! port is "ready". The Rust providers take `Rc<WorkflowStore>` at
//! construction — the same self-reference — and readiness is
//! structural (the hook traits carry exactly the required methods),
//! so create() wires the defaults and installs them. The execution
//! policy hook is host-supplied: its provider composes its own
//! catalog/transaction/handoff ports, which the host owns.

use std::rc::Rc;

use crate::agent_handoff::AgentHandoffProvider;
use crate::context_recovery::{FeedbackRecoveryProvider, PeerFeedbackRecoveryProvider};
use crate::model_route::ExecutionPolicyProvider;
use crate::reviewer_correction::ReviewerCorrectionProvider;
use crate::superseding_review::SupersedingReviewProvider;
use crate::work_error::WorkError;
use crate::workflow::{
    CoordinatorConfig, ExecutionPolicyHook, ExternalWorkflowHook, RunOnceHook, WorkflowCoordinator,
    WorkflowStore,
};
use crate::workflow_policy::WorkflowCatalog;
use crate::workflow_tx::WorkflowTxFactory;

pub type NativePolicyMatches = crate::workflow_policy::SharedNativePolicyMatcher;

/// Builds a WorkflowStore with the default sub-port providers
/// installed (WorkflowStoreFactory).
pub struct WorkflowStoreFactory {
    pub config: CoordinatorConfig,
    pub catalog: Box<dyn WorkflowCatalog>,
    pub tx_factory: Box<dyn WorkflowTxFactory>,
    pub native_policy_matches: NativePolicyMatches,
    /// Mirrors Python's retry_events inheritance from the store:
    /// whether the durable retry-event accounting is engaged.
    pub retry_events_enabled: bool,
    /// Host-composed execution policy hook (ExecutionPolicyFactory
    /// equivalent); when None the store runs without it, exactly
    /// the unset-hook state.
    pub execution_policy: Option<Box<dyn ExecutionPolicyHook>>,
}

impl WorkflowStoreFactory {
    /// Build the installed native coordinator, including its durable author-handoff
    /// policy. Each consumer owns its transaction adapter over the same store.
    pub fn with_author_handoff<C, T>(
        config: CoordinatorConfig,
        catalog: C,
        native: fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
        mut transactions: impl FnMut() -> Result<T, WorkError>,
    ) -> Result<Self, WorkError>
    where
        C: WorkflowCatalog + Clone + 'static,
        T: WorkflowTxFactory + 'static,
    {
        let handoff = AgentHandoffProvider::new(
            Box::new(transactions()?),
            Box::new(catalog.clone()),
            Box::new(native),
            config.owner.clone(),
        );
        let policy = ExecutionPolicyProvider::new(
            Box::new(catalog.clone()),
            Box::new(transactions()?),
            Box::new(native),
            config.owner.clone(),
            Box::new(handoff),
        );
        Ok(Self {
            config,
            catalog: Box::new(catalog),
            tx_factory: Box::new(transactions()?),
            native_policy_matches: Box::new(native),
            retry_events_enabled: true,
            execution_policy: Some(Box::new(policy)),
        })
    }

    pub fn create(self) -> Rc<WorkflowStore> {
        let store = Rc::new(WorkflowStore::new(
            self.config,
            self.catalog,
            self.tx_factory,
            self.native_policy_matches,
            self.retry_events_enabled,
        ));
        store.set_reviewer_correction(Box::new(ReviewerCorrectionProvider::new(Rc::clone(&store))));
        store.set_feedback_recovery(Box::new(FeedbackRecoveryProvider::new(Rc::clone(&store))));
        store.set_peer_feedback_recovery(Box::new(PeerFeedbackRecoveryProvider::new(Rc::clone(
            &store,
        ))));
        store.set_superseding_review(Box::new(SupersedingReviewProvider::new(Rc::clone(&store))));
        if let Some(hook) = self.execution_policy {
            store.set_execution_policy(hook);
        }
        store
    }
}

/// Builds the WorkflowCoordinator around a composed store
/// (WorkflowCoordinatorFactory): the external maintenance, external
/// workflow and delivery repair hooks are installed when supplied.
pub struct WorkflowCoordinatorFactory {
    pub store: Rc<WorkflowStore>,
    pub worker_id: String,
    pub interval_seconds: u64,
    pub external_maintenance: Option<Box<dyn RunOnceHook>>,
    pub external_workflow: Option<Box<dyn ExternalWorkflowHook>>,
    pub delivery_repair: Option<Box<dyn ExternalWorkflowHook>>,
}

impl WorkflowCoordinatorFactory {
    pub fn create(self) -> WorkflowCoordinator {
        let coordinator =
            WorkflowCoordinator::new(self.store, &self.worker_id, self.interval_seconds);
        if let Some(hook) = self.external_maintenance {
            coordinator.set_external_maintenance(hook);
        }
        if let Some(hook) = self.external_workflow {
            coordinator.set_external_workflow(hook);
        }
        if let Some(hook) = self.delivery_repair {
            coordinator.set_delivery_repair(hook);
        }
        coordinator
    }
}

#[cfg(test)]
#[path = "workflow_factory_test.rs"]
mod tests;
