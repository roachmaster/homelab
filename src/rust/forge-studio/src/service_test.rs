use super::*;

#[test]
fn strict_json_rejects_duplicates() {
    assert!(parse_strict_json(br#"{"a": 1, "a": 2}"#).is_err());
    assert!(parse_strict_json(br#"{"a": {"b": 1}, "c": [1, 2]}"#).is_ok());
    assert!(parse_strict_json(br#"{"a": 1, "\u0061": 2}"#).is_err());
}

#[test]
fn validators() {
    assert!(alias_ok("node-1.x"));
    assert!(!alias_ok("bad name"));
    assert!(revision_ok(&"a".repeat(40)));
    assert!(!revision_ok(&"A".repeat(40)));
    assert!(build_id_ok("12345678-1234-1234-1234-123456789012"));
    assert!(!build_id_ok("12345678-1234-1234-1234-12345678901"));
    assert!(intent_ok("key.1"));
    assert!(!intent_ok(""));
}

#[test]
fn source_recipe_shape() {
    let project = Project {
        node: "n".to_string(),
        project: "p".to_string(),
        revision: "a".repeat(40),
        repository: PathBuf::from("/srv/repo"),
        directory: "game".to_string(),
    };
    // Python: sha256(json.dumps([1, "static-web", "/srv/repo", "game"]))
    let expected = artifact::sha256_hex(br#"[1, "static-web", "/srv/repo", "game"]"#);
    assert_eq!(project.source_recipe(), expected);
}
