use super::*;

#[test]
fn normalizes_rgba_paint_attributes_and_rejects_invalid_alpha() {
    let svg = r#"<rect fill="rgba(18, 35, 49, 0.5)" stroke="rgba(0,0,0,1)"/>"#;
    let out = inkscape_compatible_svg(svg).unwrap();
    assert!(out.contains(r##"fill="#122331" fill-opacity="0.500000""##));
    assert!(out.contains(r##"stroke="#000000" stroke-opacity="1.000000""##));
    assert!(inkscape_compatible_svg(r#"<rect fill="rgba(300,0,0,0.5)"/>"#).is_err());
    assert!(inkscape_compatible_svg(r#"<rect fill="rgba(0,0,0,1.5)"/>"#).is_err());
}
