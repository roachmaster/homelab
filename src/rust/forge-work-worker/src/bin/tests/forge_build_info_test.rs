use super::*;

#[test]
fn summary_shows_failure_tail_and_full_evidence_is_retrievable() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&root).unwrap();
    let log = format!("{}failure", "界".repeat(3000));
    let metadata = json!({
        "build": {"build_number": 137}, "build_status": "failed",
        "sanitized_log_sha256": format!("{:x}", Sha256::digest(log.as_bytes())),
    });
    std::fs::write(root.join("build-info.json"), metadata.to_string()).unwrap();
    std::fs::write(root.join("build.log"), &log).unwrap();
    let summary = inspect(&root, &["summary".into()]).unwrap();
    let offset = summary["tail_offset"].as_u64().unwrap() as usize;
    assert_eq!(summary["log_tail"], &log[offset..]);
    assert!(offset > 0 && log.len() - offset <= 2048);
    assert_eq!(summary["build_number"], 137);
    assert_eq!(summary["status"], "failed");
    assert!(summary.get("sanitized_log_sha256").is_none());
    assert_eq!(inspect(&root, &["status".into()]).unwrap(), metadata);
    let page = inspect(&root, &["logs".into(), "--limit".into(), "3".into()]).unwrap();
    assert_eq!(page["text"], "界");
    std::fs::write(root.join("build.log"), "changed").unwrap();
    assert!(inspect(&root, &["summary".into()]).is_err());
    std::fs::remove_dir_all(root).unwrap();
}
