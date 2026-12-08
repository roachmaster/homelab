use super::*;
#[test]
fn descriptor_requires_exact_native_policy_and_pin_without_ast_execution() {
    let value = forge_ci_common::native_policy::native_policy_descriptor();
    let bytes = serde_json::to_vec(&value).unwrap();
    let pin = forge_ci_common::native_policy::native_policy_sha256();
    verify_native_policy_descriptor(&bytes, &pin).unwrap();
    struct NoAst;
    impl VerifierAstPort for NoAst {
        fn parse(&self, _source: &[u8]) -> Result<Value, String> {
            panic!("Native parity must not invoke a Python parser");
        }
    }
    let contract = CiGateContractFactory::new(forge_ci_common::native_policy::NATIVE_PROFILE)
        .unwrap()
        .create();
    verify_verifier_policy_parity_contract(&contract, &bytes, &NoAst).unwrap();

    assert!(verify_native_policy_descriptor(&bytes, &"0".repeat(64)).is_err());
    let mut changed = value.clone();
    changed["main_phases"][45]["argv"] = serde_json::json!(["/bin/true"]);
    let raw = serde_json::to_vec(&changed).unwrap();
    assert!(verify_native_policy_descriptor(&raw, &pin).is_err());
    let mut duplicate = bytes.clone();
    duplicate.pop();
    duplicate.extend_from_slice(b",\"version\":1}");
    assert!(verify_native_policy_descriptor(&duplicate, &pin).is_err());
}

#[test]
fn publication_worker_requires_the_exact_pin_for_each_workspace_descriptor() {
    use forge_ci_common::native_policy::*;
    let peer = serde_json::to_vec(&peer_policy_descriptor()).unwrap();
    let archived = serde_json::to_vec(&native_policy_descriptor()).unwrap();
    verify_native_policy_descriptor(&peer, &peer_policy_sha256()).unwrap();
    assert!(verify_native_policy_descriptor(&peer, &native_policy_sha256()).is_err());
    assert!(verify_native_policy_descriptor(&archived, &peer_policy_sha256()).is_err());
}
