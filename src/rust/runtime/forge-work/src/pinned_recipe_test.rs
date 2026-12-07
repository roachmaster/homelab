use super::*;

fn matches(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

fn recipe() -> Value {
    json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": "forge-coding-v10",
        "mode": "plan",
        "generation_token_limit": null,
        "policy_digest": "a".repeat(64),
    })
}

#[test]
fn parses_and_round_trips() {
    let parsed = PinnedRecipe::parse(&recipe(), "d", &matches).unwrap();
    assert_eq!(parsed.to_dict(), recipe());
    assert_eq!(parsed.digest, "d");
}

#[test]
fn rejects_unknown_fields_and_v1_policy() {
    let mut bad = recipe();
    bad["extra"] = json!(1);
    assert!(PinnedRecipe::parse(&bad, "d", &matches).is_err());
    let mut v1 = recipe();
    v1["version"] = json!(1);
    assert!(PinnedRecipe::parse(&v1, "d", &matches).is_err());
    v1["policy_digest"] = Value::Null;
    assert!(PinnedRecipe::parse(&v1, "d", &matches).is_ok());
}

#[test]
fn external_recipe_must_match_its_policy() {
    let mut external = recipe();
    external["resource_profile"] = json!("forge-external-db-v2");
    external["backend"] = json!("muse");
    external["model"] = json!(EXTERNAL_MODEL);
    external["policy_digest"] = json!(sha256_hex(b"forge-external-db-v2"));
    assert!(PinnedRecipe::parse(&external, "d", &matches).is_ok());
    external["model"] = json!("other");
    assert!(PinnedRecipe::parse(&external, "d", &matches).is_err());
}
