use super::*;

#[test]
fn scrypt_matches_python() {
    // hashlib.scrypt(b"correct horse battery staple",
    //   salt=bytes(range(16)), n=1024, r=8, p=1, dklen=32)
    let digest = scrypt(
        b"correct horse battery staple",
        &(0..16).collect::<Vec<u8>>(),
        1024,
        8,
        1,
        32,
    )
    .unwrap();
    assert_eq!(
        crate::util::hex(&digest),
        "9a9f74cc441de571a18c4bf8580ad51f86745d14b39065ad24ad92fc05c99515"
    );
}

#[test]
fn redirect_rules() {
    let prefixes = google_redirect_prefixes();
    assert!(redirect_uri_allowed(
        "https://oauth-redirect.googleusercontent.com/r/abc",
        &prefixes
    ));
    assert!(!redirect_uri_allowed(
        "https://oauth-redirect.googleusercontent.com/r/",
        &prefixes
    ));
    assert!(!redirect_uri_allowed(
        "https://evil.example.com/r/abc",
        &prefixes
    ));
    assert!(!redirect_uri_allowed(
        "https://oauth-redirect.googleusercontent.com/r/../x",
        &prefixes
    ));
}
