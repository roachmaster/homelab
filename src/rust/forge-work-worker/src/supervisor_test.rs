use super::*;

#[test]
fn unit_names() {
    let id = "12345678-1234-1234-1234-123456789012";
    assert_eq!(
        unit_name(id).unwrap(),
        "forge-coding-12345678123412341234123456789012"
    );
    assert!(valid_unit("forge-coding-12345678123412341234123456789012"));
    assert!(!valid_unit("forge-coding-XYZ"));
    assert!(unit_name("12345678-1234-1234-1234-12345678901A").is_err());
}

#[test]
fn utc_now_shape() {
    let now = utc_now();
    assert!(now.ends_with('Z'));
    assert_eq!(now.len(), 27);
}
