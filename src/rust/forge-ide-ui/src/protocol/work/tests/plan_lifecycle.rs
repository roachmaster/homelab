use super::super::*;
#[test]
fn decisions_bind_the_exact_plan_and_validate_the_target_transition() {
    for decision in [
        WorkPlanDecision::Resume,
        WorkPlanDecision::Revise,
        WorkPlanDecision::Cancel,
    ] {
        let request = WorkRequest::WorkPlanDecide {
            request_id: "decide".into(),
            project_alias: "workspace".into(),
            task_id: "11111111-1111-4111-8111-111111111111".into(),
            expected_revision: 4,
            plan_attempt_id: "22222222-2222-4222-8222-222222222222".into(),
            plan_sha256: "c".repeat(64),
            decision,
            agent_profile: "agy-primary".into(),
            idempotency_key: "same-intent".into(),
            note: "Refine the tests".into(),
            auto_repair: false,
        };
        assert!(request.is_valid());
        assert!(request.is_mutation());
        assert_eq!(request.destination(), "ide.work.plan.decide");
        let response = WorkResponse::WorkPlanDecided {
            request_id: "decide".into(),
            project_alias: "workspace".into(),
            task_id: request.task_id().unwrap().into(),
            base_revision: 4,
            revision: 5,
            mode: decision.mode(),
            status: if decision == WorkPlanDecision::Cancel {
                WorkStatus::Cancelled
            } else {
                WorkStatus::Queued
            },
        };
        let status = if decision == WorkPlanDecision::Cancel {
            200
        } else {
            202
        };
        assert!(response.valid_for(&request, status));
        assert!(!response.valid_for(&request, if status == 200 { 202 } else { 200 }));
        let mut forged = response.clone();
        if let WorkResponse::WorkPlanDecided { mode, .. } = &mut forged {
            *mode = WorkMode::Review;
        }
        assert!(!forged.valid_for(&request, status));
        let mut invalid = request.clone();
        if let WorkRequest::WorkPlanDecide { plan_sha256, .. } = &mut invalid {
            *plan_sha256 = "D".repeat(64);
        }
        assert!(!invalid.is_valid());
        let mut invalid = request.clone();
        if let WorkRequest::WorkPlanDecide { note, .. } = &mut invalid {
            *note = "x".repeat(2049);
        }
        assert!(!invalid.is_valid());
        if decision == WorkPlanDecision::Revise {
            let mut invalid = request.clone();
            if let WorkRequest::WorkPlanDecide { note, .. } = &mut invalid {
                *note = " \n".into();
            }
            assert!(!invalid.is_valid());
        }
    }
}
#[test]
fn publication_metadata_is_bounded_and_links_only_to_canonical_github_pull_requests() {
    assert!(valid_work_pr_url(
        "https://github.com/roachmaster/homelab/pull/42"
    ));
    for bad in [
        "javascript:alert(1)",
        "http://github.com/owner/repo/pull/1",
        "https://github.com.evil.test/o/r/pull/1",
        "https://github.com/o/r/pull/1?redirect=evil",
        "https://github.com/o/r/pull/1#fragment",
        "https://github.com/o/r/pull/01",
        "https://github.com/o/r/pull/0",
        "https://github.com/../r/pull/1",
        "https://github.com/o/r/issues/1",
        "https://user@github.com/o/r/pull/1",
        "https://github.com/o/r/pull/1/extra",
    ] {
        assert!(!valid_work_pr_url(bad), "{bad}");
    }
    let mut publication = WorkPublication {
        publication_id: None,
        status: WorkPublicationStatus::Published,
        branch: Some("forge/task-fixture".into()),
        commit_sha: Some("a".repeat(40)),
        pr_url: Some("https://github.com/o/r/pull/1".into()),
        summary: Some("Checks passed.".into()),
    };
    assert!(publication.is_valid());
    publication.summary = Some("é".repeat(2049));
    assert!(!publication.is_valid());
    publication.summary = None;
    publication.branch = Some("x".repeat(129));
    assert!(!publication.is_valid());
    assert!(serde_json::from_str::<WorkPublication>(
        r#"{"status":"published","lease_token":"private"}"#
    )
    .is_err());
}
