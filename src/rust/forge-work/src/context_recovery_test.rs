use super::*;

#[test]
fn constants_match_python() {
    assert_eq!(RECOVERY_POLICY, "forge-native-feedback-recovery-v1");
    assert_eq!(PEER_POLICY, "forge-native-peer-feedback-recovery-v1");
    assert_eq!(MAX_RECOVERIES, 20);
    assert_eq!(BACKOFF_SECONDS, 60);
    assert_eq!(context_recovery_actor().id, "context-recovery");
}

#[test]
fn key_shape() {
    assert!(valid_key("feedback-delivery-abc.1"));
    assert!(!valid_key(""));
    assert!(!valid_key("has space"));
}
