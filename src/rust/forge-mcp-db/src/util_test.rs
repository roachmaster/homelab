use super::*;

#[test]
fn hmac_matches_rfc4231() {
    // RFC 4231 test case 1.
    let mac = hmac_sha256(&[0x0b; 20], b"Hi There");
    assert_eq!(
        hex(&mac),
        "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
    );
}

#[test]
fn iso_round_trip() {
    assert_eq!(iso_from_epoch(0), "1970-01-01T00:00:00Z");
    assert_eq!(iso_from_epoch(1_764_000_000), "2025-11-24T16:00:00Z");
    assert_eq!(epoch_from_iso("2025-11-24T16:00:00Z"), Some(1_764_000_000));
    assert_eq!(epoch_from_iso("2025-02-29T00:00:00Z"), None);
    assert!(epoch_from_iso("2024-02-29T00:00:00Z").is_some());
    assert_eq!(epoch_from_iso("2025-11-27 18:40:00"), None);
}

#[test]
fn token_shapes() {
    assert_eq!(token_hex(6).len(), 12);
    assert_eq!(token_urlsafe(32).len(), 43);
}
