//! Offline integration coverage for `forge-ci-common` codec HMAC/webhook translation.

use forge_ci_common::codec::{compute_hmac_sha256, translate_jenkins_webhook, verify_hmac_sha256};

#[test]
fn codec_hmac_and_webhook_translation_work() {
    let secret = b"webhook-secret";
    let body = serde_json::json!({
        "name": "forge-native-candidate",
        "build": {
            "number": 12,
            "phase": "COMPLETED",
            "status": "SUCCESS",
            "full_url": "https://jenkins.example.com/job/forge-native-candidate/12/",
            "timestamp": 1_764_936_000_000_i64,
            "duration": 1500
        }
    })
    .to_string()
    .into_bytes();

    let sig = compute_hmac_sha256(secret, &body).unwrap();
    verify_hmac_sha256(secret, &body, Some(&sig)).unwrap();
    let zero_sig = format!("sha256={}", "0".repeat(64));
    assert!(verify_hmac_sha256(secret, &body, Some(&zero_sig)).is_err());

    let ev = translate_jenkins_webhook(
        &body,
        "homelab",
        "primary",
        "https://jenkins.example.com",
        Some("deliv-1".into()),
        Some(&sig),
        Some(secret),
        None,
    )
    .unwrap();
    assert_eq!(ev.build_number, Some(12));

    for bad_body in [
        &b""[..],
        b"[]",
        b"{}",
        br#"{"name":"x","build":{"phase":"UNKNOWN","timestamp":1}}"#,
    ] {
        assert!(translate_jenkins_webhook(
            bad_body,
            "homelab",
            "primary",
            "https://jenkins.example.com",
            None,
            None,
            None,
            Some("2026-01-01T00:00:00Z".into()),
        )
        .is_err());
    }
}
