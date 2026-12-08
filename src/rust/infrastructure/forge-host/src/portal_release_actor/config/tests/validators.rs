//! Config validators: strict decode, gate refs, and the fixed boundary.

use super::super::*;
use serde_json::json;

#[test]
fn strict_decode_rejects_duplicate_keys() {
    assert!(decode(br#"{"a": 1, "a": 2}"#).is_err());
    assert!(decode(br#"{"a": {"b": 1, "b": 2}}"#).is_err());
    assert!(decode(br#"{"a": "a", "b": ["a", "a"]}"#).is_ok());
    assert!(decode(br#"{"x": "x"}"#).is_ok());
}

#[test]
fn gate_ref_shapes() {
    assert!(is_gate_ref(&"a".repeat(64)));
    assert!(is_gate_ref("forge-sdlc-jenkins-v3:main"));
    assert!(is_gate_ref("forge-sdlc-jenkins-v2:branch/feature-x"));
    assert!(is_gate_ref("forge-sdlc-jenkins-v4:main"));
    assert!(!is_gate_ref("forge-sdlc-jenkins-v5:main"));
    assert!(!is_gate_ref("forge-sdlc-jenkins-v2:branch/-bad"));
    assert!(!is_gate_ref("forge-sdlc-jenkins-v2:other"));
}

#[test]
fn config_fixed_boundary() {
    let mut raw = json!({
        "owner": "lrocha", "project_alias": "homelab",
        "repository": "roachmaster/homelab",
        "canonical_repo": "/home/lrocha/repos/homelab",
        "ci_results_root": "/var/lib/forge-provisioning/delivery-ci-results",
        "releases_root": "/opt/homelab-forge/releases",
        "web_config_root": "/etc/homelab-forge/web",
        "state_root": "/var/lib/forge-provisioning/portal-release",
        "override": "/etc/systemd/system/homelab-web.service.d/50-release.conf",
        "replay_archive_root": "/opt/homelab-forge/replay-archive",
        "web_user": "homelab-web", "web_group": "homelab-web",
        "source_account": "lrocha",
        "source_github_config_dir": "/home/lrocha/.config/gh",
        "candidate_port": 8789, "expected_abi": 18,
    });
    for abi in 14..=19 {
        raw["expected_abi"] = json!(abi);
        let config = ActorConfig::parse(&raw).unwrap();
        assert_eq!(config.candidate_port, 8789);
        assert_eq!(config.expected_abi, abi);
    }
    for invalid in [
        json!(13),
        json!(20),
        json!(0),
        json!(-1),
        json!(65535),
        json!(19.0),
        json!("19"),
        json!(true),
        Value::Null,
    ] {
        raw["expected_abi"] = invalid;
        assert!(ActorConfig::parse(&raw).is_err());
    }
    raw["expected_abi"] = json!(19);
    raw["project_alias"] = json!("other");
    assert!(ActorConfig::parse(&raw).is_err());
}

#[test]
fn native_profile_artifact_commands_match_release_assets_argv() {
    let native = artifact_commands_for_profile(forge_ci_common::native_policy::NATIVE_PROFILE);
    let legacy = artifact_commands();
    assert_eq!(native.len(), 2);
    assert_eq!(
        native[0],
        json!({"argv": [
        "/opt/forge-ci/toolchain/bin/cargo","build","--manifest-path","src/rust/Cargo.toml",
        "--offline","--locked","--release","-p","forge-portal-web","--bin","forge-ide-web-host",
        "--features","host,playtest-mount,studio-mount","--jobs","2"
    ],"returncode":0})
    );
    assert_eq!(
        native[1],
        json!({"argv": ["/usr/bin/make", "release-assets"], "returncode": 0})
    );
    let v3 = artifact_commands_for_profile("forge-sdlc-jenkins-v3");
    assert_eq!(v3, legacy);
}
