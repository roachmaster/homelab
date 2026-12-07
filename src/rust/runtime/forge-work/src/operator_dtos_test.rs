use super::*;

fn id(n: u8) -> uuid::Uuid {
    uuid::Uuid::parse_str(&format!("{n:08x}-0000-0000-0000-000000000000")).unwrap()
}

#[test]
fn override_dto_rules_and_intent() {
    let dto = ExternalPlanApproveOverride::new(
        "homelab",
        id(1),
        id(2),
        id(3),
        id(4),
        &"a".repeat(64),
        3,
        2,
        "key-1",
        "operator accepted",
        "ticket-9",
        true,
    )
    .unwrap();
    let intent = dto.intent("owner-1");
    assert_eq!(intent["action"], json!("plan_approve_override"));
    assert_eq!(intent["workflow_id"], json!(id(1).to_string()));
    // No confirmation, no override.
    assert!(ExternalPlanApproveOverride::new(
        "homelab",
        id(1),
        id(2),
        id(3),
        id(4),
        &"a".repeat(64),
        3,
        2,
        "key-1",
        "operator accepted",
        "ticket-9",
        false,
    )
    .is_err());
    // A reason containing a newline is a Cc violation here.
    assert!(ExternalPlanApproveOverride::new(
        "homelab",
        id(1),
        id(2),
        id(3),
        id(4),
        &"a".repeat(64),
        3,
        2,
        "key-1",
        "two\nlines",
        "ticket-9",
        true,
    )
    .is_err());
}

#[test]
fn continuation_and_recovery_intents() {
    let continuation = ExternalRetryPolicyContinuation::new(
        "homelab",
        id(1),
        id(2),
        id(3),
        1,
        1,
        id(4),
        "retry it",
    )
    .unwrap();
    assert_eq!(
        continuation.intent("o")["policy"],
        json!(RETRY_EVENT_POLICY_ID)
    );
    let recovery = ExternalInfrastructureRetry::new(
        "homelab",
        id(1),
        id(2),
        1,
        1,
        id(3),
        "fixed",
        &"b".repeat(40),
    )
    .unwrap();
    assert_eq!(
        recovery.intent("o")["deployed_fix_revision"],
        json!("b".repeat(40))
    );
    assert!(AuthorHandoff::new("homelab", id(1), 0, None, id(2)).is_err());
    assert!(AuthorHandoff::new("homelab", id(1), 1, None, id(2)).is_ok());
}
