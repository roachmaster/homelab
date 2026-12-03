use super::*;

#[test]
fn digests_match_python() {
    assert_eq!(
        policy_digest(POLICY_ID).unwrap(),
        "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523"
    );
    assert_eq!(
        policy_digest(AGY_POLICY_ID).unwrap(),
        "223cba6fa54a1d6c809ed8ab84d7b96b140962e5dbe026bc28cc3a42a29b3130"
    );
    assert!(policy_digest("forge-coding-v9").is_none());
}

#[test]
fn agy_policy_is_antigravity_only() {
    assert!(native_policy_digest(AGY_POLICY_ID, "antigravity").is_ok());
    assert!(native_policy_digest(AGY_POLICY_ID, "codex").is_err());
    assert!(native_policy_digest(POLICY_ID, "codex").is_ok());
    assert!(native_policy_digest(POLICY_ID, "other").is_err());
}
