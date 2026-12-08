use super::*;

#[test]
fn binding_keeps_operator_paths_and_cache_settings_and_pins_each_artifact() {
    let bundle = Bundle {
        public: b"verifier".to_vec(),
        child: b"child".to_vec(),
        policy: serde_json::to_vec(&native_policy_descriptor()).unwrap(),
        binary_name: "forge-native-ci-check",
        release: PathBuf::from("/opt/forge-ci/fixture"),
    };
    let mut config = json!({"cargo_cache":{"enabled":true},"work_root":"/example"});
    bundle.bind(&mut config).unwrap();
    assert_eq!(config["cargo_cache"]["enabled"], true);
    assert_eq!(config["work_root"], "/example");
    assert_eq!(config["result_version"], 4);
    assert_eq!(config["verifier_sha256"], sha256_hex(b"verifier"));
    assert_eq!(config["child_sha256"], sha256_hex(b"child"));
    assert_eq!(config["policy_sha256"], sha256_hex(&bundle.policy));
    assert_eq!(config["policy_path"], "/opt/forge-ci/fixture/policy.json");
    assert_eq!(config["verification_profile"], NATIVE_PROFILE);
}

#[test]
fn peer_descriptor_has_its_own_immutable_path_and_pinned_digest() {
    let bundle = Bundle {
        public: b"verifier".to_vec(),
        child: b"child".to_vec(),
        policy: serde_json::to_vec(&peer_policy_descriptor()).unwrap(),
        binary_name: "forge-native-ci-check",
        release: PathBuf::from("/opt/forge-ci/fixture"),
    };
    let mut config = json!({});
    bundle.bind(&mut config).unwrap();
    assert_eq!(
        config["policy_path"],
        "/opt/forge-ci/fixture/peer-policy.json"
    );
    assert_eq!(
        config["policy_sha256"],
        forge_ci_common::native_policy::peer_policy_sha256()
    );
    assert_ne!(
        config["policy_sha256"],
        forge_ci_common::native_policy::native_policy_sha256()
    );
}

#[test]
fn native_chart_stages_the_same_peer_descriptor_as_the_installer() {
    let pin = include_str!(
        "../../../../../../resources/deploy/k8s/charts/forge-native-ci/files/peer-policy.sha256"
    );
    assert_eq!(
        pin.trim(),
        forge_ci_common::native_policy::peer_policy_sha256()
    );
}
