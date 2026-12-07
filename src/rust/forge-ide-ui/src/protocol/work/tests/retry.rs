use super::super::*;
#[test]
fn event_allowance_is_strict_and_independent_of_task_totals() {
    let raw = serde_json::json!({"event_id":"11111111-1111-4111-8111-111111111111","kind":"tests","used":4,"limit":20,"status":"open"});
    let event: WorkRetryEvent = serde_json::from_value(raw.clone()).unwrap();
    assert!(event.is_valid());
    assert_eq!(event.label(), "Fixing tests · Retry 4/20");
    for (field, value) in [("used", 21), ("limit", 19), ("limit", 21)] {
        let mut changed = raw.clone();
        changed[field] = value.into();
        assert!(!serde_json::from_value::<WorkRetryEvent>(changed)
            .unwrap()
            .is_valid());
    }
    let mut exhausted = event;
    exhausted.status = WorkRetryStatus::Exhausted;
    assert!(!exhausted.is_valid());
    exhausted.used = 20;
    assert!(exhausted.is_valid());
}
