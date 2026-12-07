use super::*;
use crate::publication::verifier_parity::VerifierAstPort;
#[test]
fn frozen_keyword_defaults_and_handlers_preserve_structural_fields() {
    let ast = RustAstPort
        .parse(
            b"def check(*, required, limit=1e-7):\n try: pass\n except ValueError as exc: pass\n",
        )
        .unwrap();
    assert_eq!(
        ast["body"][0]["args"]["kw_defaults"],
        json!([null,{"_type":"Constant","kind":null,"value":{"$float":"1e-07"}}])
    );
    let handler = &ast["body"][0]["body"][0]["handlers"][0];
    assert_eq!(handler["type"]["id"], "ValueError");
    assert_eq!(handler["name"], "exc");
}
