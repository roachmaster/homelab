use crate::util::png::{canonical_png, encode_rgba_png, parse_png_dimensions, push_chunk};

#[test]
fn encode_and_canonicalize_roundtrip() {
    let pixels = vec![10, 20, 30, 255, 40, 50, 60, 128];
    let png = encode_rgba_png(2, 1, &pixels).unwrap();
    assert_eq!(parse_png_dimensions(&png).unwrap(), (2, 1));
    assert_eq!(canonical_png(&png).unwrap(), png);
}

#[test]
fn canonical_png_strips_text_chunk_and_rejects_bad_crc() {
    let mut png = encode_rgba_png(1, 1, &[255, 0, 0, 255]).unwrap();
    let iend_start = png.len() - 12;
    let iend = png.split_off(iend_start);
    push_chunk(&mut png, b"tEXt", b"Comment\0noise");
    png.extend_from_slice(&iend);
    let stripped = canonical_png(&png).unwrap();
    assert!(stripped.len() < png.len());

    let mut corrupted = stripped.clone();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0xff;
    assert!(canonical_png(&corrupted).is_err());
}
