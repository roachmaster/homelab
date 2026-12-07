use super::*;
use crate::conflict_scan::{ConflictAction, ConflictEvidence};

fn base_ctx(conflicts: Vec<ClassifiedConflict>, verdict: ScanVerdict) -> ConflictContext {
    ConflictContext {
        base: "main".into(),
        candidate: "feature/agy".into(),
        merge_base: "0".repeat(40),
        verdict,
        conflicts,
    }
}

fn human_ev() -> HumanEditEvidence {
    HumanEditEvidence {
        commit: "b".repeat(40),
        author: "Leonardo Rocha".into(),
        email: "leo@homelab".into(),
        subject: "Manual policy edit".into(),
    }
}

#[test]
fn clean_context_builds_empty_plan() {
    let ctx = base_ctx(Vec::new(), ScanVerdict::Clean);
    let plan = build_merge_plan(&ctx, None).unwrap();
    assert!(plan.steps.is_empty());
    assert!(!plan.is_escalation());
}

#[test]
fn generated_only_builds_regenerate_step() {
    let ctx = base_ctx(
        vec![ClassifiedConflict {
            path: "src/rust/forge-ide-web/assets/app.js".into(),
            class: ConflictClass::Generated,
            action: ConflictAction::RegenerateNeverHandMerge,
            evidence: ConflictEvidence {
                owning_task: None,
                generator: Some("forge-repo ui build".into()),
                last_human_edit: None,
                reason: "generated".into(),
            },
        }],
        ScanVerdict::MechanicallyResolvable,
    );
    let plan = build_merge_plan(&ctx, None).unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert!(matches!(
        &plan.steps[0],
        MergeStep::Regenerate { command, paths }
        if command == "forge-repo ui build" && paths == &["src/rust/forge-ide-web/assets/app.js"]
    ));
}

#[test]
fn manual_change_preserves_by_default_and_reconciles_on_ci_signal() {
    let ctx = base_ctx(
        vec![ClassifiedConflict {
            path: "src/rust/runtime/forge-work/src/policy.rs".into(),
            class: ConflictClass::ManualChange,
            action: ConflictAction::Preserve,
            evidence: ConflictEvidence {
                owning_task: None,
                generator: None,
                last_human_edit: Some(human_ev()),
                reason: "manual edit".into(),
            },
        }],
        ScanVerdict::MechanicallyResolvable,
    );

    let default_plan = build_merge_plan(&ctx, None).unwrap();
    assert_eq!(default_plan.steps.len(), 1);
    assert!(matches!(
        default_plan.steps[0],
        MergeStep::PreserveManual { .. }
    ));

    let reconcile_plan =
        build_merge_plan(&ctx, Some(CiReconciliationSignal::ReconciliationNeeded)).unwrap();
    assert_eq!(reconcile_plan.steps.len(), 2);
    assert!(matches!(
        reconcile_plan.steps[0],
        MergeStep::PreserveManual { .. }
    ));
    assert!(matches!(
        reconcile_plan.steps[1],
        MergeStep::Reconcile { .. }
    ));
}

#[test]
fn mixed_task_owned_and_generated_preserves_order() {
    let ctx = base_ctx(
        vec![
            ClassifiedConflict {
                path: "src/rust/forge-ide-web/assets/app.js".into(),
                class: ConflictClass::Generated,
                action: ConflictAction::RegenerateNeverHandMerge,
                evidence: ConflictEvidence {
                    owning_task: None,
                    generator: Some("forge-repo ui build".into()),
                    last_human_edit: None,
                    reason: "generated".into(),
                },
            },
            ClassifiedConflict {
                path: "src/rust/runtime/forge-work/src/owned.rs".into(),
                class: ConflictClass::TaskOwned,
                action: ConflictAction::ReplayTask,
                evidence: ConflictEvidence {
                    owning_task: Some("task-1".into()),
                    generator: None,
                    last_human_edit: None,
                    reason: "owned".into(),
                },
            },
        ],
        ScanVerdict::MechanicallyResolvable,
    );
    let plan = build_merge_plan(&ctx, None).unwrap();
    assert_eq!(plan.steps.len(), 2);
    assert!(matches!(plan.steps[0], MergeStep::Rebase { .. }));
    assert!(matches!(plan.steps[1], MergeStep::Regenerate { .. }));
}

#[test]
fn shared_semantic_emits_sole_escalation_step_with_zero_mutations() {
    let ctx = base_ctx(
        vec![
            ClassifiedConflict {
                path: "src/rust/forge-ide-web/assets/app.js".into(),
                class: ConflictClass::Generated,
                action: ConflictAction::RegenerateNeverHandMerge,
                evidence: ConflictEvidence {
                    owning_task: None,
                    generator: Some("forge-repo ui build".into()),
                    last_human_edit: None,
                    reason: "generated".into(),
                },
            },
            ClassifiedConflict {
                path: "src/rust/runtime/forge-work/src/router.rs".into(),
                class: ConflictClass::SharedSemantic,
                action: ConflictAction::EscalateAsDecision,
                evidence: ConflictEvidence {
                    owning_task: None,
                    generator: None,
                    last_human_edit: None,
                    reason: "semantic collision".into(),
                },
            },
        ],
        ScanVerdict::NeedsJudgment,
    );
    let plan = build_merge_plan(&ctx, None).unwrap();
    assert!(plan.is_escalation());
    assert_eq!(plan.steps.len(), 1);
    assert!(matches!(
        &plan.steps[0],
        MergeStep::EscalateAsDecision { conflicts } if conflicts.len() == 1
    ));
}

#[test]
fn merge_plan_validate_forbids_mutating_step_after_escalation_and_contradictions() {
    let bad_escalate = MergePlan {
        base: "main".into(),
        candidate: "feature/x".into(),
        merge_base: "0".repeat(40),
        scan_verdict: ScanVerdict::NeedsJudgment,
        ci_signal: None,
        steps: vec![
            MergeStep::EscalateAsDecision {
                conflicts: vec![ClassifiedConflict {
                    path: "a.rs".into(),
                    class: ConflictClass::SharedSemantic,
                    action: ConflictAction::EscalateAsDecision,
                    evidence: ConflictEvidence {
                        owning_task: None,
                        generator: None,
                        last_human_edit: None,
                        reason: "conflict".into(),
                    },
                }],
            },
            MergeStep::Regenerate {
                command: "forge-repo ui build".into(),
                paths: vec!["b.js".into()],
            },
        ],
    };
    assert!(matches!(
        bad_escalate.validate(),
        Err(RepoToolError::Violation(_))
    ));

    let contradictory = MergePlan {
        base: "main".into(),
        candidate: "feature/x".into(),
        merge_base: "0".repeat(40),
        scan_verdict: ScanVerdict::MechanicallyResolvable,
        ci_signal: None,
        steps: vec![
            MergeStep::PreserveManual {
                paths: vec!["same.rs".into()],
                evidence: vec![human_ev()],
            },
            MergeStep::Regenerate {
                command: "forge-repo ui build".into(),
                paths: vec!["same.rs".into()],
            },
        ],
    };
    assert!(matches!(
        contradictory.validate(),
        Err(RepoToolError::Violation(_))
    ));
}

#[test]
fn exit_codes_match_addendum_contract() {
    let plan = MergePlan {
        base: "main".into(),
        candidate: "feature/x".into(),
        merge_base: "0".repeat(40),
        scan_verdict: ScanVerdict::Clean,
        ci_signal: None,
        steps: Vec::new(),
    };
    let mk = |status| MergeOrchestrateReport {
        status,
        plan: plan.clone(),
        executed_steps: Vec::new(),
        decision: None,
        reexpressed_context: None,
        refusal: None,
    };
    assert_eq!(mk(MergeOrchestrateStatus::Clean).exit_code(), 0);
    assert_eq!(mk(MergeOrchestrateStatus::Completed).exit_code(), 0);
    assert_eq!(mk(MergeOrchestrateStatus::Reconciled).exit_code(), 0);
    assert_eq!(mk(MergeOrchestrateStatus::Refused).exit_code(), 2);
    assert_eq!(mk(MergeOrchestrateStatus::NeedsDecision).exit_code(), 3);
    assert_eq!(mk(MergeOrchestrateStatus::StoppedDiverged).exit_code(), 4);
}
