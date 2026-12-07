use super::*;
use crate::publication::ci_phases::EVENT_PROFILE;

fn commands() -> Vec<Vec<String>> {
    vec![
        vec!["/usr/bin/make".to_string(), "ci".to_string()],
        vec!["/usr/bin/make".to_string(), "ui-qa".to_string()],
    ]
}

#[test]
fn accounting_projects_exact_sequential_receipts() {
    let receipt = json!({"checks": [
        {"index": 0, "argv": ["/usr/bin/make", "ci"], "returncode": 0},
        {"index": 1, "argv": ["/usr/bin/make", "ui-qa"], "returncode": 3},
    ]});
    let accounting = native_check_accounting(&commands(), Some(&receipt));
    assert!(accounting.valid);
    assert!(!accounting.complete);
    assert_eq!(accounting.failed_index, Some(1));
    assert_eq!(accounting.checks[0]["status"], json!("passed"));
    assert_eq!(accounting.checks[1]["status"], json!("failed"));
}

#[test]
fn accounting_rejects_rows_after_a_failure() {
    let receipt = json!({"checks": [
        {"index": 0, "argv": ["/usr/bin/make", "ci"], "returncode": 1},
        {"index": 1, "argv": ["/usr/bin/make", "ui-qa"], "returncode": 0},
    ]});
    let accounting = native_check_accounting(&commands(), Some(&receipt));
    assert!(!accounting.valid);
    assert!(accounting
        .checks
        .iter()
        .all(|check| check["status"] == json!("not_run")));
}

#[test]
fn accounting_rejects_out_of_range_returncodes() {
    let receipt = json!({"checks": [
        {"index": 0, "argv": ["/usr/bin/make", "ci"], "returncode": 300},
    ]});
    assert!(!native_check_accounting(&commands(), Some(&receipt)).valid);
}

#[test]
fn binding_versions_follow_the_profile() {
    assert_eq!(binding_version(LEGACY_PROFILE).unwrap(), VERSION);
    assert_eq!(binding_version(SCOPED_PROFILE).unwrap(), SCOPED_VERSION);
    assert_eq!(
        binding_version(EVENT_PROFILE).unwrap(),
        "forge-native-jenkins-v3"
    );
    assert_eq!(
        binding_version(forge_ci_common::native_policy::NATIVE_PROFILE).unwrap(),
        "forge-native-jenkins-v4"
    );
    assert!(binding_version("forge-sdlc-jenkins-unknown").is_err());
}

#[test]
fn accounting_only_completes_after_a_passing_receipt_for_every_check() {
    let commands = commands();
    let first = json!({"index": 0, "argv": commands[0], "returncode": 0});
    let second = json!({"index": 1, "argv": commands[1], "returncode": 0});
    let partial = native_check_accounting(&commands, Some(&json!({"checks": [first]})));
    assert!(partial.valid);
    assert!(!partial.complete);
    assert_eq!(partial.failed_index, None);
    assert_eq!(partial.checks[0]["status"], "passed");
    assert_eq!(partial.checks[1]["status"], "not_run");

    let full = native_check_accounting(&commands, Some(&json!({"checks": [first, second]})));
    assert!(full.valid);
    assert!(full.complete);
    assert_eq!(full.failed_index, None);
    for (check, command) in full.checks.iter().zip(&commands) {
        assert_eq!(check["status"], "passed");
        assert_eq!(check["command"], json!(command));
    }
}

#[test]
fn accounting_preserves_an_exact_check_killed_by_a_signal() {
    let commands = commands();
    let receipt = json!({"checks": [{"index": 0, "argv": commands[0], "returncode": -15}]});
    let accounting = native_check_accounting(&commands, Some(&receipt));
    assert!(accounting.valid);
    assert!(!accounting.complete);
    assert_eq!(accounting.failed_index, Some(0));
    assert_eq!(accounting.checks[0]["status"], "failed");
    assert_eq!(accounting.checks[1]["status"], "not_run");
}

#[test]
fn accounting_discards_evidence_for_malformed_or_reordered_entries() {
    let commands = commands();
    let first = json!({"index": 0, "argv": commands[0], "returncode": 0});
    let second = json!({"index": 1, "argv": commands[1], "returncode": 0});
    let invalid_rows = [
        Value::Null,
        json!({"index": true, "argv": commands[1], "returncode": 0}),
        json!({"index": 1, "argv": commands[0], "returncode": 0}),
        json!({"index": 1, "argv": commands[1], "returncode": false}),
        json!({"index": 1, "argv": commands[1], "returncode": 0, "extra": true}),
        json!({"index": 2, "argv": commands[1], "returncode": 0}),
    ];
    let mut receipts = vec![
        None,
        Some(json!({})),
        Some(json!({"checks": {}})),
        Some(json!({"checks": [first, second, second]})),
        Some(json!({"checks": [second, first]})),
    ];
    receipts.extend(invalid_rows.map(|row| Some(json!({"checks": [first, row]}))));

    for receipt in receipts {
        let accounting = native_check_accounting(&commands, receipt.as_ref());
        assert!(!accounting.valid, "{receipt:?}");
        assert!(!accounting.complete, "{receipt:?}");
        assert_eq!(accounting.failed_index, None);
        assert_eq!(accounting.checks.len(), commands.len());
        assert!(accounting
            .checks
            .iter()
            .all(|check| check["status"] == "not_run"));
    }
}
