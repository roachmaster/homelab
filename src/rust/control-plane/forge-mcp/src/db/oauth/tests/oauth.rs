use crate::db::oauth::{google_redirect_prefixes, redirect_uri_allowed, scrypt};

#[test]
fn scrypt_rfc7914_vector() {
    let digest = scrypt(b"password", b"NaCl", 1024, 8, 16, 64).unwrap();
    assert_eq!(
        crate::db::util::hex(&digest),
        "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622 \
         eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640"
            .replace(char::is_whitespace, "")
    );
}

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
        crate::db::util::hex(&digest),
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
