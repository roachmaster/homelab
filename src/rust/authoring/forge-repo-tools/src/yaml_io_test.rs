use super::*;

#[test]
fn strict_yaml_roundtrips_and_rejects_duplicate_keys() {
    let parsed = load_yaml_strict("a: 1\nb:\n  - x\n  - y\n").unwrap();
    assert_eq!(parsed["a"], 1);
    let dumped = dump_yaml(&parsed).unwrap();
    assert_eq!(load_yaml_strict(&dumped).unwrap(), parsed);
    assert!(load_yaml_strict("a: 1\na: 2\n").is_err());
    assert!(load_yaml_strict("   \n").is_err());
}
