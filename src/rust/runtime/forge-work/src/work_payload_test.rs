use super::*;

const KINDS: [WorkKind; 15] = [
    WorkKind::Submit,
    WorkKind::Get,
    WorkKind::List,
    WorkKind::Events,
    WorkKind::Cancel,
    WorkKind::Result,
    WorkKind::Accept,
    WorkKind::Resume,
    WorkKind::PlanDecide,
    WorkKind::ReviewDecide,
    WorkKind::Repair,
    WorkKind::PublicationRetry,
    WorkKind::CicdStageLog,
    WorkKind::ApproveExternalPlanOverride,
    WorkKind::RecoverExternalReviewInfrastructure,
];

#[test]
fn destinations_are_exact() {
    let expected = [
        "work.submit",
        "work.get",
        "work.list",
        "work.events",
        "work.cancel",
        "work.result",
        "work.accept",
        "work.resume",
        "work.plan_decide",
        "work.review_decide",
        "work.repair",
        "work.publication_retry",
        "work.cicd_stage_log",
        "work.approve_external_plan_override",
        "work.recover_external_review_infrastructure",
    ];
    for (kind, destination) in KINDS.iter().zip(expected.iter()) {
        assert_eq!(kind.destination(), *destination);
        assert!(route_key(*kind).is_ok());
    }
}

#[test]
fn category_counts_are_5_4_6() {
    let count = |category: WorkCategory| KINDS.iter().filter(|k| k.category() == category).count();
    assert_eq!(count(WorkCategory::Read), 5);
    assert_eq!(count(WorkCategory::Control), 4);
    assert_eq!(count(WorkCategory::Decision), 6);
}
