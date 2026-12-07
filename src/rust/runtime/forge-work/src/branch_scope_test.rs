use super::*;

#[test]
fn slug_and_scope_match_python() {
    // Pinned against work_external_workflow.canonical_branch_slug.
    assert_eq!(
        canonical_branch_slug("Feature/Fix_Thing.Now").unwrap(),
        "feature-fix_thing.now-c666980f678e8970"
    );
    assert_eq!(
        derive_branch_scope(
            &"c".repeat(40),
            &"d".repeat(40),
            Some("Feature/Fix_Thing.Now")
        )
        .unwrap(),
        "branch/feature-fix_thing.now-c666980f678e8970"
    );
    assert_eq!(
        derive_branch_scope(&"d".repeat(40), &"d".repeat(40), None).unwrap(),
        "main"
    );
    assert_eq!(
        derive_branch_scope(&"c".repeat(40), &"d".repeat(40), None).unwrap(),
        "detached"
    );
    assert!(derive_branch_scope(&"c".repeat(40), &"d".repeat(40), Some("main")).is_err());
    assert_eq!(
        validate_branch_scope("main", &"d".repeat(40), &"d".repeat(40)).unwrap(),
        "main"
    );
    assert!(validate_branch_scope("branch/bad..slug", &"c".repeat(40), &"d".repeat(40)).is_err());
    assert!(validate_branch_name("bad//name").is_err());
    assert!(validate_branch_name("-leading").is_err());
    assert!(validate_branch_name("ok/name.lock").is_err());
}
