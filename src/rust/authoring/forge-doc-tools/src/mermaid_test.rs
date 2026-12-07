use super::*;

#[test]
fn validate_svg_accepts_clean_svg_and_rejects_active_or_external_content() {
    let clean = br##"<svg xmlns="http://www.w3.org/2000/svg"><a href="#local"/><rect width="10" height="10"/></svg>"##;
    assert!(validate_svg_bytes(clean, "ok.svg").is_ok());

    let script = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    assert!(validate_svg_bytes(script, "bad.svg").is_err());

    let fo = br#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject/></svg>"#;
    assert!(validate_svg_bytes(fo, "bad.svg").is_err());

    let onclick = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect onclick="x()"/></svg>"#;
    assert!(validate_svg_bytes(onclick, "bad.svg").is_err());

    let ext = br#"<svg xmlns="http://www.w3.org/2000/svg"><image xlink:href="https://evil.example/a.png"/></svg>"#;
    assert!(validate_svg_bytes(ext, "bad.svg").is_err());

    let leaked = br#"<svg xmlns="http://www.w3.org/2000/svg"><!-- file:///etc/passwd --></svg>"#;
    assert!(validate_svg_bytes(leaked, "bad.svg").is_err());
}
