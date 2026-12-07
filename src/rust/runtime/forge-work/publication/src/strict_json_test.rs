use super::*;

#[test]
fn strict_parse_rejects_duplicates_and_trailing_data() {
    assert_eq!(
        strict_parse(br#"{"a":1,"a":2}"#),
        Err(StrictJsonError::Duplicate)
    );
    assert_eq!(
        strict_parse(br#"{"a":{"b":1,"b":2}}"#),
        Err(StrictJsonError::Duplicate)
    );
    assert_eq!(strict_parse(b"{} {}"), Err(StrictJsonError::Invalid));
    assert_eq!(strict_parse(b"NaN"), Err(StrictJsonError::Invalid));
    assert_eq!(strict_parse(&[0xff, 0xfe]), Err(StrictJsonError::Invalid));
    let value = strict_parse(br#"{"a":[1,2.5,true,null,"x"]}"#).unwrap();
    assert_eq!(value["a"][1], serde_json::json!(2.5));
}
