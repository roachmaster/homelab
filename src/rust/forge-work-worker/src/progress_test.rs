use super::*;

#[test]
fn report_validation() {
    let good = serde_json::json!({"version": 1, "sequence": 1, "kind": "plan", "summary": "Plan"});
    assert!(validate_report(&good, Some(1)).is_ok());
    let wrong_kind =
        serde_json::json!({"version": 1, "sequence": 2, "kind": "plan", "summary": "x"});
    assert!(validate_report(&wrong_kind, Some(2)).is_err());
    let control =
        serde_json::json!({"version": 1, "sequence": 1, "kind": "plan", "summary": "bad\u{0007}"});
    assert!(validate_report(&control, None).is_err());
}

#[test]
fn writers_publish_once_in_order_under_a_shared_lock() {
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    assert!(write_report(&dir, "progress", "early").is_err());
    write_report(&dir, "plan", "Investigate").unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| write_report(&dir, "progress", "Checked").unwrap());
        }
    });
    let mut reader = ProgressReader::new(dir.clone(), Box::new(|_, _, _| Ok(()))).unwrap();
    reader.poll().unwrap();
    assert_eq!(reader.accepted.len(), 5);
    assert!(write_report(&dir, "plan", "second plan").is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn names_shapes() {
    assert_eq!(report_name("000001.json"), Some(1));
    assert_eq!(report_name("000129.json"), None);
    assert!(temp_name(".report-0123456789abcdef0123456789abcdef.tmp"));
    assert!(!temp_name(".report-xyz.tmp"));
}
