//! CI log pagination and delivery evidence binding.

use super::delivery_main_binding;
use serde_json::json;

const ACTION: &str = "11111111-1111-4111-8111-11111111111a";
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn byte_pages_bind_digest_offset_and_whole_utf8_boundaries() {
    let bytes = "éxxx".as_bytes();
    let first = super::page_bytes(bytes, None, 0, 3).unwrap();
    assert_eq!(first.content, "éx");
    let cursor = first.next_cursor.unwrap();
    let (digest, offset) = super::parse_token(&cursor).unwrap();
    assert_eq!(offset, 3);
    let next = super::page_bytes(bytes, Some(&digest), offset as usize, 3).unwrap();
    assert_eq!(next.content, "xx");
    assert!(next.next_cursor.is_none());
    assert!(next.prev_cursor.is_some());
    assert!(matches!(
        super::page_bytes(bytes, Some(&"0".repeat(64)), 3, 3),
        Err(forge_work::WorkError::Rejected { status: 409, .. })
    ));
    for (offset, limit) in [(1, 3), (bytes.len() + 1, 3), (0, 1)] {
        assert!(matches!(
            super::page_bytes(bytes, None, offset, limit),
            Err(forge_work::WorkError::Rejected { status: 400, .. })
        ));
    }
    assert!(super::parse_token(&format!("{}.01", "a".repeat(64))).is_none());
    assert!(super::parse_token(&format!("{}.0", "A".repeat(64))).is_none());
}

#[test]
fn exact_delivery_binds_main_run() {
    let delivery = json!({
        "verification_id": ACTION,
        "commit_sha": COMMIT,
        "verification": {"status": "running"},
    });
    let (action, commit) = delivery_main_binding(Some(&delivery));
    assert_eq!(action.map(|a| a.to_string()), Some(ACTION.to_string()));
    assert_eq!(commit, Some(COMMIT.to_string()));
}

#[test]
fn missing_or_malformed_delivery_binds_nothing() {
    for delivery in [
        json!(null),
        json!({"verification_id": ACTION, "commit_sha": COMMIT}),
        json!({"verification_id": ACTION.to_uppercase(), "commit_sha": COMMIT,
               "verification": {}}),
        json!({"verification_id": ACTION, "commit_sha": "abc", "verification": {}}),
        json!({"verification_id": ACTION, "commit_sha": COMMIT.to_uppercase(),
               "verification": {}}),
        json!({"verification_id": "not-a-uuid", "commit_sha": COMMIT,
               "verification": {}}),
    ] {
        assert_eq!(
            delivery_main_binding(Some(&delivery)),
            (None, None),
            "{delivery}"
        );
    }
    assert_eq!(delivery_main_binding(None), (None, None));
}
