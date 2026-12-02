use super::*;

#[test]
fn bearer_and_token_shapes_are_redacted() {
    let value = concat!(
        "Authorization: Bearer abc123token and ghp_",
        "abcdefghijklmnopqrstuvwxyz0123456789 done"
    );
    let out = diagnostic_text(value, 65536);
    assert!(!out.contains("abc123token"), "{out}");
    assert!(!out.contains("ghp_"), "{out}");
    assert!(out.contains("[redacted]"), "{out}");
    assert!(out.ends_with("done"), "{out}");
}

#[test]
fn pem_block_is_redacted_whole() {
    let value =
        "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIsecret\n-----END RSA PRIVATE KEY-----\nafter";
    let out = diagnostic_text(value, 65536);
    assert!(!out.contains("MIIsecret"), "{out}");
    assert!(out.contains("before") && out.contains("after"), "{out}");
}

#[test]
fn control_chars_are_stripped_and_output_is_bounded() {
    let value = "a\u{7}b\tc\nd";
    assert_eq!(diagnostic_text(value, 65536), "ab\tc\nd");
    let long = "x".repeat(100);
    assert_eq!(diagnostic_text(&long, 10).len(), 10);
    let wide = "\u{20ac}".repeat(10);
    let out = diagnostic_text(&wide, 10);
    assert!(out.len() <= 10 && !out.is_empty());
}
