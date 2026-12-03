use super::*;
use serde_json::json;

#[test]
fn parse_ts_absolute_vectors() {
    assert_eq!(parse_ts("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(
        parse_ts("1970-01-02T00:00:00+00:00"),
        Some(86_400_000_000_000)
    );
    // Leap day, a known epoch second (951825600).
    assert_eq!(
        parse_ts("2000-02-29T12:00:00Z"),
        Some(951_825_600_000_000_000)
    );
    // Postgres renders fractional seconds trimmed.
    assert_eq!(
        parse_ts("2026-11-27T10:00:00.5+00:00").unwrap()
            - parse_ts("2026-11-27T10:00:00+00:00").unwrap(),
        500_000_000
    );
    // Offsets normalize to the same instant.
    assert_eq!(
        parse_ts("2026-11-27T12:30:00+02:30"),
        parse_ts("2026-11-27T10:00:00Z")
    );
    assert_eq!(
        parse_ts("2026-11-27 10:00:00+00:00"),
        parse_ts("2026-11-27T10:00:00Z")
    );
    // Naive and malformed values never parse.
    assert_eq!(parse_ts("2026-11-27T10:00:00"), None);
    assert_eq!(parse_ts("not-a-time"), None);
    assert!(ts_ge(
        "2026-11-27T10:00:00.5+00:00",
        "2026-11-27T10:00:00+00:00"
    ));
    assert!(!ts_ge(
        "2026-11-27T09:59:59+00:00",
        "2026-11-27T10:00:00+00:00"
    ));
}

#[test]
fn key_and_digest_shapes() {
    assert!(valid_key("native-deadline-abc.1_2"));
    assert!(!valid_key(""));
    assert!(!valid_key("has space"));
    assert!(!valid_key(&"x".repeat(129)));
    assert!(is_digest64(&"a".repeat(64)));
    assert!(!is_digest64(&"A".repeat(64)));
    assert!(!is_digest64(&"a".repeat(63)));
}

fn recipe(version: i64) -> PinnedRecipe {
    PinnedRecipe {
        version,
        backend: "codex".to_string(),
        model: "gpt-5".to_string(),
        resource_profile: "forge-coding-v10".to_string(),
        mode: "implement".to_string(),
        policy_digest: Some("a".repeat(64)),
        digest: "d".to_string(),
    }
}

#[test]
fn ready_for_recipe_matching() {
    let rows = vec![json!({
        "projects": ["homelab"],
        "profiles": [{
            "alias": "codex-author", "backend": "codex",
            "model": "gpt-5", "modes": ["plan", "implement"],
        }],
    })];
    assert!(ready_for_recipe(
        &rows,
        "homelab",
        "codex-author",
        "implement",
        &recipe(2)
    ));
    assert!(!ready_for_recipe(
        &rows,
        "homelab",
        "codex-author",
        "review",
        &recipe(2)
    ));
    assert!(!ready_for_recipe(
        &rows,
        "other",
        "codex-author",
        "implement",
        &recipe(2)
    ));
    assert!(!ready_for_recipe(
        &rows,
        "homelab",
        "codex-author",
        "implement",
        &recipe(1)
    ));
    let mut other = recipe(2);
    other.model = "gpt-4".to_string();
    assert!(!ready_for_recipe(
        &rows,
        "homelab",
        "codex-author",
        "implement",
        &other
    ));
}

#[test]
fn bound_authorities_validate() {
    let workflow_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let task = json!({
        "id": task_id.to_string(),
        "workflow_id": workflow_id.to_string(),
        "latest_attempt_id": attempt_id.to_string(),
        "revision": 3,
        "mode": "implement",
        "status": "needs_reconcile",
    });
    let native = BoundNativeRetryAuthority {
        workflow_id,
        task_id,
        attempt_id,
        revision: 3,
    };
    assert!(native.validate(&task, "native_timeout").is_ok());
    assert_eq!(
        native.validate(&task, "code"),
        Err(WorkError::rejected(403, "denied"))
    );
    let mut moved = task.clone();
    moved["revision"] = json!(4);
    assert!(native.validate(&moved, "native_timeout").is_err());

    let review_id = Uuid::new_v4();
    let preparation = BoundPreparationRetryAuthority {
        workflow_id,
        task_id,
        attempt_id,
        revision: 3,
        review_id,
    };
    let mut awaiting = task.clone();
    awaiting["status"] = json!("awaiting_review");
    assert!(preparation.validate(&awaiting, "code").is_ok());
    assert!(preparation.validate(&task, "code").is_err());
    assert!(preparation
        .validate_review_decision(ReviewDecision::RetryInfrastructure, review_id)
        .is_ok());
    assert!(preparation
        .validate_review_decision(ReviewDecision::Approve, review_id)
        .is_err());
    assert!(preparation
        .validate_review_decision(ReviewDecision::RetryInfrastructure, Uuid::new_v4())
        .is_err());
}
