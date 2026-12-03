use super::*;

#[test]
fn parse_png_dimensions_reads_big_endian_ihdr() {
    let mut png = Vec::from(&PNG_SIGNATURE[..]);
    png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    png.extend_from_slice(&390u32.to_be_bytes());
    png.extend_from_slice(&664u32.to_be_bytes());
    assert_eq!(parse_png_dimensions(&png).unwrap(), (390, 664));
    assert!(parse_png_dimensions(b"not a png").is_err());
}
