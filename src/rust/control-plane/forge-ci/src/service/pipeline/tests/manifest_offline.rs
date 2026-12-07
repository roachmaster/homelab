use crate::service::pipeline::manifest::{
    build_manifest_contract, validate_manifest_hash, ManifestError,
};
use forge_ci_common::native_policy::NATIVE_PROFILE;

#[test]
fn computes_real_sha256_per_scope_and_enforces_stage_contract() {
    let main_contract = build_manifest_contract(NATIVE_PROFILE, "main").unwrap();
    let branch_contract = build_manifest_contract(NATIVE_PROFILE, "branch/feature-agy").unwrap();

    assert_eq!(main_contract.gate_manifest_sha256.len(), 64);
    assert!(main_contract
        .gate_manifest_sha256
        .bytes()
        .all(|b| b.is_ascii_hexdigit()));
    assert_ne!(
        main_contract.gate_manifest_sha256,
        branch_contract.gate_manifest_sha256
    );
    assert_eq!(main_contract.gate_profile_ref, "forge-sdlc-jenkins-v4:main");
    assert_eq!(
        branch_contract.gate_profile_ref,
        "forge-sdlc-jenkins-v4:branch/feature-agy"
    );
    assert!(main_contract.requires_real_db);
    assert!(main_contract.requires_browser);
    assert!(!branch_contract.requires_real_db);
    assert!(!branch_contract.requires_browser);
    assert!(branch_contract.stage_count < main_contract.stage_count);

    // Deterministic across repeated evaluations.
    let main_again = build_manifest_contract(NATIVE_PROFILE, "main").unwrap();
    assert_eq!(main_contract, main_again);
}

#[test]
fn rejects_literal_profile_strings_bad_scopes_and_mismatched_digests() {
    let main_contract = build_manifest_contract(NATIVE_PROFILE, "main").unwrap();
    assert!(validate_manifest_hash(&main_contract, None).is_ok());
    assert!(
        validate_manifest_hash(&main_contract, Some(&main_contract.gate_manifest_sha256)).is_ok()
    );

    let err_literal = validate_manifest_hash(&main_contract, Some("forge-sdlc-jenkins-v4:main"))
        .expect_err("literal profile ref must never pass as manifest sha256");
    assert!(matches!(err_literal, ManifestError::InvalidDigest(_)));

    let err_mismatch = validate_manifest_hash(&main_contract, Some(&"0".repeat(64))).unwrap_err();
    assert!(matches!(err_mismatch, ManifestError::DigestMismatch { .. }));

    assert!(matches!(
        build_manifest_contract("forge-sdlc-jenkins-v3", "main"),
        Err(ManifestError::UnsupportedProfile(_))
    ));
    assert!(matches!(
        build_manifest_contract(NATIVE_PROFILE, "../escape"),
        Err(ManifestError::InvalidScope(_))
    ));
}
