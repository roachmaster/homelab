use super::*;

#[test]
fn rustc_versions_scan_like_the_regex() {
    assert_eq!(
        last_rustc_version(b"noise rustc 1.85.0 more\nrustc 1.86.1\n"),
        Some("1.86.1".to_string())
    );
    assert_eq!(last_rustc_version(b"rustc1.2.3 xrustc 9.9.9"), None);
    assert_eq!(last_rustc_version(b"nothing"), None);
}
