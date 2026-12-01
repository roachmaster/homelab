use super::*;
fn row(mode: &str, kind: &str, path: &str) -> Vec<u8> {
    format!("{mode} {kind} {} 1\t{path}\0", "a".repeat(40)).into_bytes()
}
#[test]
fn complete_tree_admission_rejects_unsafe_entries_without_blanket_fixture_exclusions() {
    assert_eq!(
        validate_tree(&row("100644", "blob", "src/main.rs")).unwrap(),
        ["src/main.rs"]
    );
    for bad in [
        row("120000", "blob", "link"),
        row("160000", "commit", "submodule"),
        row("100644", "blob", "../escape"),
        row("100644", "blob", ".git/config"),
        row("100644", "blob", ".GIT/config"),
        row("100644", "blob", "/absolute"),
        row("100644", "blob", "control\nname"),
    ] {
        assert!(validate_tree(&bad).is_err());
    }
    assert!(validate_tree(&row("100644", "blob", "fixtures/target/expected.json")).is_ok());
    assert!(validate_tree(&row("100644", "blob", "fixtures/node_modules/package.json")).is_ok());
    let mut duplicate = row("100644", "blob", "source");
    duplicate.extend(row("100755", "blob", "source"));
    assert!(validate_tree(&duplicate).is_err());
    let depth = (0..66).map(|_| "a").collect::<Vec<_>>().join("/");
    assert!(validate_tree(&row("100644", "blob", &depth)).is_err());
}
#[test]
fn preparation_classifications_are_closed_and_preserve_all_five_reference_reasons() {
    for (input, expected) in [
        ("native_policy_pin_mismatch", "gate_manifest_mismatch"),
        ("child_digest_mismatch", "verifier_digest_mismatch"),
        ("source_bound", "source_bounds_exceeded"),
        ("file_unavailable", "io_unavailable"),
        ("git_observation_failed", "checkout_failed"),
    ] {
        assert_eq!(classify_prepare_failure(input), expected);
    }
}
