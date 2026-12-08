//! Byte-for-byte replay from the single-root capture at 0af83d3e (PR #114).
//! The host_boundaries fixture sealed five local test executables named by their
//! binary bytes. Only the protected inventory bytes and authenticated reference
//! used by the role verifier are retained here.
use super::*;
use sha2::{Digest, Sha256};

#[test]
fn archived_single_root_inventory_still_verifies_all_five_roles() {
    let raw = include_bytes!("tests/v1/inventory.json");
    let main =
        crate::strict_json::strict_parse(include_bytes!("tests/v1/main-reference.json")).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(raw)),
        "4919b9e1b06fc08ab2e819dfe83c26f8197ff4fc33d471e797136f10a95b7dcc"
    );
    for role in roles() {
        let sha = format!("{:x}", Sha256::digest(role.binary.as_bytes()));
        verify_role(&main, raw, &role.name, &sha).unwrap();
    }
    let mut wrong_policy = main.clone();
    wrong_policy["policy_sha256"] = serde_json::json!(crate::native_policy::peer_policy_sha256());
    assert!(verify_role(
        &wrong_policy,
        raw,
        "portal",
        &format!("{:x}", Sha256::digest(b"forge-ide-web-host"))
    )
    .is_err());
}
