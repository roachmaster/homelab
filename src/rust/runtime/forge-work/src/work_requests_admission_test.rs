use super::*;
#[test]
fn private_proof_requires_canonical_exact_bound_identity() {
    let proof = serde_json::json!({"operation_id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","generation":1,"lease_token":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"});
    assert!(DeliveryAdmission::from_value(&proof).is_ok());
    for (field, value) in [
        ("generation", serde_json::json!(0)),
        ("generation", serde_json::json!(true)),
        ("generation", serde_json::json!(2147483648_i64)),
        (
            "lease_token",
            serde_json::json!("BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB"),
        ),
        ("extra", serde_json::json!(1)),
    ] {
        let mut bad = proof.clone();
        bad[field] = value;
        assert!(DeliveryAdmission::from_value(&bad).is_err());
    }
}
