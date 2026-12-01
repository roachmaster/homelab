use super::*;
use crate::ci_phases::EVENT_PROFILE;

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
}
