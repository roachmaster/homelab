use super::*;

#[test]
fn constants_match_python() {
    assert_eq!(
        SUPERSEDING_LEGACY_REASON,
        "Peer review could not safely continue: PeerReviewError"
    );
    assert_eq!(SUPERSEDING_POLICY, "forge-peer-context-supersession-v1");
}
