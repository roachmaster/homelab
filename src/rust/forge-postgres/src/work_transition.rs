//! Private, transaction-bound workflow transition proof. No public wire flag or
//! caller actor string can mint this capability.
use crate::{tx::Tx, work_store::PgWorkStore};
use forge_work::WorkError;
use serde_json::Value;
use uuid::Uuid;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Plan,
    Review,
    Resume,
    Handoff,
}
pub(crate) struct Target<'a> {
    pub project: &'a str,
    pub task: Uuid,
    pub revision: i64,
    pub workflow_required: bool,
}
pub(crate) struct ValidatedTransition {
    transaction: u64,
    owner: String,
    project: String,
    task: Uuid,
    revision: i64,
    operation: Operation,
    recipe: Option<forge_work::pinned_recipe::PinnedRecipe>,
    attestation: Option<Value>,
    plan_direction: Option<(Option<Uuid>, Uuid)>,
}
impl ValidatedTransition {
    /// Called only after the typed domain authority has validated under this
    /// transaction's existing task/workflow/action locks.
    pub(crate) fn bind(
        tx: &Tx<'_, '_>,
        store: &PgWorkStore,
        target: &Target<'_>,
        operation: Operation,
    ) -> Self {
        Self {
            transaction: tx.scope_id(),
            owner: store.owner.clone(),
            project: target.project.into(),
            task: target.task,
            revision: target.revision,
            operation,
            recipe: None,
            attestation: None,
            plan_direction: None,
        }
    }
    pub(crate) fn with_recipe(mut self, recipe: &forge_work::pinned_recipe::PinnedRecipe) -> Self {
        self.recipe = Some(recipe.clone());
        self
    }
    pub(crate) fn recipe(&self, digest: &str, mode: &str) -> Result<Value, WorkError> {
        let recipe = self
            .recipe
            .as_ref()
            .ok_or_else(|| WorkError::rejected(403, "denied"))?;
        if recipe.digest != digest || recipe.mode != mode {
            return Err(WorkError::rejected(403, "denied"));
        }
        Ok(recipe.to_dict())
    }
    pub(crate) fn with_attestation(mut self, value: Value) -> Self {
        self.attestation = Some(value);
        self
    }
    pub(crate) fn attestation(&self) -> Option<&Value> {
        self.attestation.as_ref()
    }
    pub(crate) fn with_plan_direction(mut self, review: Option<Uuid>, attempt: Uuid) -> Self {
        self.plan_direction = Some((review, attempt));
        self
    }
    pub(crate) fn review_exception(&self) -> Option<(Uuid, Uuid)> {
        self.plan_direction
            .and_then(|(review, attempt)| review.map(|review| (review, attempt)))
    }
}
pub(crate) fn require_in_scope(
    tx_scope_id: u64,
    owner: &str,
    target: Target<'_>,
    operation: Operation,
    permit: Option<&ValidatedTransition>,
) -> Result<(), WorkError> {
    if let Some(permit) = permit {
        if permit.transaction != tx_scope_id
            || permit.owner != owner
            || permit.project != target.project
            || permit.task != target.task
            || permit.revision != target.revision
            || permit.operation != operation
        {
            return Err(WorkError::rejected(403, "denied"));
        }
    } else if target.workflow_required {
        return Err(WorkError::rejected(409, "not_reviewable"));
    }
    Ok(())
}
pub(crate) fn require(
    tx: &Tx<'_, '_>,
    store: &PgWorkStore,
    target: Target<'_>,
    operation: Operation,
    permit: Option<&ValidatedTransition>,
) -> Result<(), WorkError> {
    require_in_scope(tx.scope_id(), &store.owner, target, operation, permit)
}
