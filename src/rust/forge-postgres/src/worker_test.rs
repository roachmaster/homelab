use super::*;
use serde_json::json;

fn full_payload() -> Value {
    json!({
        "task_id": "task-1",
        "project_alias": "homelab",
        "base_revision": "a3ec03b",
        "mode": "implement",
        "agent_profile": "muse-db-primary",
        "prompt": "do the thing",
        "acceptance_criteria": "it works",
        "recipe": {"id": "rust-ci"},
        "attempt_id": "11111111-1111-1111-1111-111111111111",
        "attempt_token": "22222222-2222-2222-2222-222222222222",
        "worker_id": "worker-1",
        "incarnation": "33333333-3333-3333-3333-333333333333",
        "lease_expires_at": "2026-11-27T05:00:00Z",
        "deadline_at": "2026-11-28T05:00:00Z",
        "unit_name": "forge-coding-worker"
    })
}

#[test]
fn from_json_decodes_full_payload() {
    let claim = Claim::from_json(full_payload()).unwrap();
    assert_eq!(claim.task_id, "task-1");
    assert_eq!(
        claim.attempt_id.to_string(),
        "11111111-1111-1111-1111-111111111111"
    );
    assert_eq!(claim.resume_attempt_id, None);
    assert_eq!(claim.workflow_id, None);
}

#[test]
fn from_json_decodes_optional_context() {
    let mut payload = full_payload();
    payload["resume_attempt_id"] = json!("44444444-4444-4444-4444-444444444444");
    payload["feedback_sha256"] = json!("ab12");
    payload["workflow_review_id"] = json!("55555555-5555-5555-5555-555555555555");
    let claim = Claim::from_json(payload).unwrap();
    assert_eq!(
        claim.resume_attempt_id.map(|u| u.to_string()).as_deref(),
        Some("44444444-4444-4444-4444-444444444444")
    );
    assert_eq!(claim.feedback_sha256.as_deref(), Some("ab12"));
    assert_eq!(
        claim.workflow_review_id.map(|u| u.to_string()).as_deref(),
        Some("55555555-5555-5555-5555-555555555555")
    );
}

#[test]
fn from_json_missing_field_is_protocol() {
    let mut payload = full_payload();
    payload.as_object_mut().unwrap().remove("task_id");
    assert!(matches!(
        Claim::from_json(payload),
        Err(AdapterError::Protocol(_))
    ));
}

#[test]
fn from_json_malformed_uuid_is_protocol() {
    let mut payload = full_payload();
    payload["attempt_id"] = json!("not-a-uuid");
    assert!(matches!(
        Claim::from_json(payload),
        Err(AdapterError::Protocol(_))
    ));
}

#[test]
fn supplied_malformed_continuation_authority_is_not_erased() {
    for field in [
        "parent_task_id",
        "plan_decision_id",
        "feedback_id",
        "workflow_feedback_review_id",
    ] {
        for value in [
            json!(false),
            json!("not-uuid"),
            json!("AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA"),
        ] {
            let mut payload = full_payload();
            payload[field] = value;
            assert!(Claim::from_json(payload).is_err(), "{field}");
        }
    }
    for field in [
        "feedback_sha256",
        "repair_candidate_commit",
        "workflow_feedback_sha256",
    ] {
        let mut payload = full_payload();
        payload[field] = json!(1);
        assert!(Claim::from_json(payload).is_err(), "{field}");
    }
}

#[test]
fn renew_status_parse() {
    assert!(matches!(
        RenewStatus::parse("renewed"),
        Ok(RenewStatus::Renewed)
    ));
    assert!(matches!(
        RenewStatus::parse("lease_expired"),
        Ok(RenewStatus::LeaseExpired)
    ));
    assert!(matches!(
        RenewStatus::parse("deadline_exceeded"),
        Ok(RenewStatus::DeadlineExceeded)
    ));
    assert!(matches!(
        RenewStatus::parse("task_cancelled"),
        Ok(RenewStatus::TaskCancelled)
    ));
    assert!(matches!(
        RenewStatus::parse("task_gone"),
        Ok(RenewStatus::TaskGone)
    ));
    assert!(matches!(
        RenewStatus::parse("bogus"),
        Err(AdapterError::Protocol(_))
    ));
}

#[test]
fn renew_deadline_decodes() {
    let decoded = RenewDeadline::from_json(json!({
        "status": "renewed",
        "deadline_at": "2026-11-28T05:00:00Z",
        "extended": true
    }))
    .unwrap();
    assert_eq!(decoded.status, RenewStatus::Renewed);
    assert_eq!(decoded.deadline_at.as_deref(), Some("2026-11-28T05:00:00Z"));
    assert!(decoded.extended);
}

#[test]
fn publish_receipt_decodes_with_and_without_result() {
    let with = PublishReceipt::from_json(json!({
        "task_id": "11111111-1111-1111-1111-111111111111",
        "project_alias": "homelab",
        "attempt_id": "22222222-2222-2222-2222-222222222222",
        "outcome": "awaiting_review",
        "outcome_digest": "deadbeef",
        "revision": 7,
        "status": "awaiting_review",
        "result": {
            "attempt_id": "22222222-2222-2222-2222-222222222222",
            "sha256": "cafe",
            "byte_count": 42,
            "chunk_count": 1
        }
    }))
    .unwrap();
    assert_eq!(with.revision, 7);
    assert_eq!(with.result.as_ref().map(|r| r.byte_count), Some(42));
    let mut bare = json!({
        "task_id": "11111111-1111-1111-1111-111111111111",
        "project_alias": "homelab",
        "attempt_id": "22222222-2222-2222-2222-222222222222",
        "outcome": "failed",
        "outcome_digest": "deadbeef",
        "revision": 8,
        "status": "failed",
        "result": null
    });
    let without = PublishReceipt::from_json(bare.clone()).unwrap();
    assert_eq!(without.result, None);
    bare.as_object_mut().unwrap().remove("outcome_digest");
    assert!(matches!(
        PublishReceipt::from_json(bare),
        Err(AdapterError::Protocol(_))
    ));
}

#[test]
fn exact_key_shapes_serialize() {
    let manifest = ResultManifest {
        sha256: "ab".to_string(),
        byte_count: 3,
        chunk_count: 1,
    };
    assert_eq!(
        manifest.to_json(),
        json!({"sha256": "ab", "byte_count": 3, "chunk_count": 1})
    );
    let proof = StopProof {
        unit_name: "forge-coding-worker-x".to_string(),
        scope_stopped: true,
        source: "systemd".to_string(),
        checked_at: "2026-11-27T05:00:00Z".to_string(),
    };
    assert_eq!(
        proof.to_json(),
        json!({"unit_name": "forge-coding-worker-x", "scope_stopped": true, "source": "systemd", "checked_at": "2026-11-27T05:00:00Z"})
    );
    let profile = AdvertisedProfile {
        alias: "codex-primary".to_string(),
        backend: "codex".to_string(),
        model: "gpt-5".to_string(),
        modes: vec!["plan".to_string(), "implement".to_string()],
    };
    assert_eq!(
        profile.to_json(),
        json!({"alias": "codex-primary", "backend": "codex", "model": "gpt-5", "modes": ["plan", "implement"]})
    );
}
