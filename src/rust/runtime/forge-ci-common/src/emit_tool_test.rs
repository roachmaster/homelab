use super::*;
use std::io::Write;

fn temp_file(contents: &[u8]) -> String {
    let path = std::env::temp_dir().join(format!(
        "forge-emit-tool-test-{}-{}.json",
        std::process::id(),
        contents.len()
    ));
    let mut file = std::fs::File::create(&path).expect("create");
    file.write_all(contents).expect("write");
    path.to_string_lossy().to_string()
}

#[test]
fn preview_translates_a_webhook_without_dispatching() {
    let payload = temp_file(
        br#"{"name": "forge-native-candidate", "build": {"number": 7, "timestamp": 1700000000000, "phase": "COMPLETED", "status": "SUCCESS", "full_url": "https://jenkins.example.com/job/forge-native-candidate/7/", "scm": {"commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "branch": "main"}}}"#,
    );
    let argv: Vec<String> = [
        "--project",
        "homelab",
        "--instance",
        "primary",
        "--origin",
        "https://jenkins.example.com",
        "--payload-file",
        &payload,
    ]
    .iter()
    .map(|item| item.to_string())
    .collect();
    let (code, stdout, stderr) = execute(&argv, &|_| None);
    assert_eq!(code, 0, "stderr: {stderr}");
    let parsed: Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(parsed["action"], "preview");
    assert_eq!(parsed["event"]["event_kind"], "build_completed");
    assert_eq!(parsed["event"]["build_number"], 7);
}

#[test]
fn missing_target_is_a_codec_error() {
    let payload = temp_file(br#"{"build": {}}"#);
    let argv: Vec<String> = [
        "--project",
        "homelab",
        "--instance",
        "primary",
        "--payload-file",
        &payload,
    ]
    .iter()
    .map(|item| item.to_string())
    .collect();
    let (code, _stdout, stderr) = execute(&argv, &|_| None);
    assert_eq!(code, 2);
    assert!(stderr.contains("invalid_configuration"), "stderr: {stderr}");
}

#[test]
fn emit_without_token_file_exits_three() {
    let payload = temp_file(
        br#"{"name": "forge-native-candidate", "build": {"number": 7, "timestamp": 1700000000000, "phase": "COMPLETED", "status": "SUCCESS", "full_url": "https://jenkins.example.com/job/forge-native-candidate/7/"}}"#,
    );
    let argv: Vec<String> = [
        "--action",
        "emit",
        "--project",
        "homelab",
        "--instance",
        "primary",
        "--origin",
        "https://jenkins.example.com",
        "--payload-file",
        &payload,
    ]
    .iter()
    .map(|item| item.to_string())
    .collect();
    let (code, _stdout, stderr) = execute(&argv, &|_| None);
    assert_eq!(code, 3);
    assert!(stderr.contains("token_file_required"), "stderr: {stderr}");
}
