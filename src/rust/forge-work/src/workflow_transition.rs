//! Closed, server-only workflow decisions executed by the current transaction.
//! No variant is decoded from public JSON; each carries an existing typed proof.
use crate::{
    decision_requests::{PlanDecideRequest, ReviewDecideRequest},
    work_requests::ResumeRequest,
};
pub enum WorkflowTransition<'a> {
    Plan {
        request: &'a PlanDecideRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::workflow::BoundDelegatedAuthority,
    },
    Review {
        request: &'a ReviewDecideRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::workflow::BoundDelegatedAuthority,
    },
    ResumeCorrected {
        request: &'a ResumeRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::reviewer_correction::BoundReviewerCorrectionAuthority,
    },
    ResumeNativeRetry {
        request: &'a ResumeRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::workflow_ingress::BoundNativeRetryAuthority,
    },
    ResumePlanLineage {
        request: &'a ResumeRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::plan_lineage::BoundPlanLineageAuthority,
    },
    ResumeUnstarted {
        request: &'a ResumeRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::workflow_continuation::BoundUnstartedPlanAuthority,
    },
    ResumePlanDirection {
        request: &'a ResumeRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::workflow_continuation::BoundPlanDirectionAuthority,
    },
    ResumeProviderModel {
        request: &'a ResumeRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::model_route::BoundProviderModelAuthority,
    },
    ResumeBinaryPin {
        request: &'a ResumeRequest,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        authority: &'a crate::model_route::BoundBinaryPinAuthority,
    },
    ReviewPreparation {
        request: &'a ReviewDecideRequest,
        authority: &'a crate::workflow_ingress::BoundPreparationRetryAuthority,
    },
    ReviewOwner {
        request: &'a ReviewDecideRequest,
        authority: &'a crate::owner_reverification::BoundOwnerVerificationAuthority,
    },
    ReviewPostfix {
        request: &'a ReviewDecideRequest,
        authority: &'a crate::native_ci_postfix::BoundPostfixVerificationAuthority,
    },
    Handoff {
        command: &'a crate::operator_dtos::AuthorHandoff,
        target_profile: &'a str,
        recipe: &'a crate::pinned_recipe::PinnedRecipe,
        workspace_digest: Option<&'a str>,
        authority: &'a crate::agent_handoff::BoundAuthorHandoffAuthority,
    },
}
