use super::*;
use uuid::Uuid;

#[test]
fn source_keys_match_python() {
    let workflow = Uuid::from_u128(1);
    let peer = Uuid::from_u128(2);
    assert_eq!(
        owner_source_key(workflow),
        "owner-code-resume:00000000-0000-0000-0000-000000000001"
    );
    assert_eq!(
        followup_source_key(workflow, peer),
        "owner-code-resume-v2:00000000-0000-0000-0000-000000000001:00000000-0000-0000-0000-000000000002"
    );
    assert_eq!(
        verification_source_key(workflow),
        "owner-verification-retry:00000000-0000-0000-0000-000000000001"
    );
}
