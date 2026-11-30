use super::*;
use serde_json::json;

#[test]
fn superseded_only_before_the_floor() {
    let task = json!({"status": "cancelled", "updated_at": "2026-11-20T10:00:00+00:00"});
    assert!(superseded_by_revival(
        &task,
        Some("2026-11-21T10:00:00+00:00")
    ));
    assert!(!superseded_by_revival(
        &task,
        Some("2026-11-19T10:00:00+00:00")
    ));
    assert!(!superseded_by_revival(&task, None));
    let queued = json!({"status": "queued", "updated_at": "2026-11-20T10:00:00+00:00"});
    assert!(!superseded_by_revival(
        &queued,
        Some("2026-11-21T10:00:00+00:00")
    ));
}

#[test]
fn revival_validation() {
    let id = uuid::Uuid::nil();
    assert!(validate_revival("homelab", &id, "key-1", "a note").is_ok());
    assert!(validate_revival("homelab", &id, "key-1", "bad\u{7}note").is_err());
    assert!(validate_revival("homelab", &id, "key-1", "line\nbreak").is_ok());
    assert!(validate_revival("homelab", &id, "key 1", "note").is_err());
}
