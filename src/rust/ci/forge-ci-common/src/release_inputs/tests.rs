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

#[test]
fn phase_four_inventory_replays_only_under_its_two_module_policy() {
    use crate::native_policy::{
        cutover_policy_descriptor, cutover_policy_sha256, peer_policy_sha256,
    };
    let raw = include_bytes!("tests/v2/inventory.json");
    let mut main =
        crate::strict_json::strict_parse(include_bytes!("tests/v2/main-reference.json")).unwrap();
    let input = crate::strict_json::strict_parse(raw).unwrap();
    let descriptor = serde_json::to_vec(&cutover_policy_descriptor()).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(descriptor)),
        cutover_policy_sha256()
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(raw)),
        "d8c66693d907d534e8894ae717eab366847d4aae6a9c8f0611c2417ba1de76ca"
    );
    for role in roles() {
        verify_role(
            &main,
            raw,
            &role.name,
            input["roles"][&role.name]["sha256"].as_str().unwrap(),
        )
        .unwrap();
    }
    main["policy_sha256"] = serde_json::json!(peer_policy_sha256());
    main["release_build_inputs"]["policy_sha256"] = serde_json::json!(peer_policy_sha256());
    assert!(verify_role(
        &main,
        raw,
        "ci",
        input["roles"]["ci"]["sha256"].as_str().unwrap()
    )
    .is_err());
}
