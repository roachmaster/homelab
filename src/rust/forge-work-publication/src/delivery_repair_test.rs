use super::*;

#[test]
fn bounded_truncates_on_byte_budget() {
    assert_eq!(bounded("abcdef", 3), "abc");
    assert_eq!(bounded("abc", 10), "abc");
    // A multi-byte character split by the budget drops.
    assert_eq!(bounded("aébc", 2), "a");
}

#[test]
fn intent_digest_omits_false_auto_repair() {
    let digest = submit_intent_digest("p", "b", "plan", "a", "x", "y", false, None, None);
    let with_repair = submit_intent_digest("p", "b", "plan", "a", "x", "y", true, None, None);
    assert_ne!(digest, with_repair);
    assert_eq!(digest.len(), 64);
}
