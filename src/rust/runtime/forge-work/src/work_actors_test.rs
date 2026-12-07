use super::*;

#[test]
fn test_actor_kind_round_trip() {
    let kinds = [
        ActorKind::Operator,
        ActorKind::Coordinator,
        ActorKind::Worker,
        ActorKind::Agent,
        ActorKind::Service,
        ActorKind::System,
    ];

    for kind in kinds {
        assert_eq!(ActorKind::parse(kind.as_str()), Some(kind));
    }
}

#[test]
fn test_cause_round_trip() {
    let causes = [
        Cause::LeaseLost,
        Cause::DeadlineExceeded,
        Cause::ScopeStopped,
        Cause::Interrupted,
        Cause::OperatorRequest,
        Cause::WorkflowCancelled,
        Cause::BudgetExhausted,
        Cause::Superseded,
        Cause::MalformedOutput,
        Cause::PolicyUnavailable,
        Cause::ContextUnavailable,
        Cause::ResourceBound,
        Cause::AgentInput,
        Cause::AgentFailed,
    ];

    for cause in causes {
        assert_eq!(Cause::parse(cause.as_str()), Some(cause));
    }
}

#[test]
fn test_allowed_for() {
    assert!(Cause::LeaseLost.allowed_for(crate::work_events::EventKind::NeedsReconcile));
    assert!(Cause::OperatorRequest.allowed_for(crate::work_events::EventKind::Cancelled));
    assert!(Cause::MalformedOutput.allowed_for(crate::work_events::EventKind::Failed));
    assert!(!Cause::BudgetExhausted.allowed_for(crate::work_events::EventKind::Failed));
}
