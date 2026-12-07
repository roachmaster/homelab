use crate::yaml::{parse_schema, parse_value};
use forge_template::{Field, Schema, Value};
use std::collections::BTreeMap;

#[test]
fn parses_all_value_variants() {
    let yaml = r#"
empty: null
flag: true
count: -7
big: 9223372036854775807
ratio: 2.5
label: "hello"
items:
  - 1
  - "two"
"#;
    let value = parse_value(yaml, "test_data.yaml").expect("valid yaml value");
    assert_eq!(
        value,
        Value::Object(BTreeMap::from([
            ("big".into(), Value::Int(i64::MAX)),
            ("count".into(), Value::Int(-7)),
            ("empty".into(), Value::Null),
            ("flag".into(), Value::Bool(true)),
            (
                "items".into(),
                Value::List(vec![Value::Int(1), Value::Text("two".into())])
            ),
            ("label".into(), Value::Text("hello".into())),
            ("ratio".into(), Value::Float(2.5)),
        ]))
    );
}

#[test]
fn rejects_non_string_mapping_key_with_filename() {
    let err = parse_value("123: bad\n", "my_data.yaml").unwrap_err();
    assert!(err.contains("my_data.yaml"), "err: {err}");
    assert!(err.contains("string mapping key"), "err: {err}");
}

#[test]
fn rejects_non_finite_float_with_filename() {
    let err = parse_value("x: .inf\n", "inf_data.yaml").unwrap_err();
    assert!(err.contains("inf_data.yaml"), "err: {err}");
    assert!(err.contains("non-finite float"), "err: {err}");
}

#[test]
fn parses_all_seven_schema_variants() {
    let schema_yaml = r#"
type: object
allow_unknown: true
fields:
  nothing:
    schema: "null"
    required: false
  flag:
    schema: bool
    required: true
  count:
    schema:
      type: int
    required: true
  ratio:
    schema: float
    required: false
  title:
    schema: text
    required: true
  tags:
    schema:
      type: list
      item: text
    required: false
"#;
    let schema = parse_schema(schema_yaml, "test_schema.yaml").expect("valid schema");
    assert_eq!(
        schema,
        Schema::Object {
            allow_unknown: true,
            fields: BTreeMap::from([
                (
                    "nothing".into(),
                    Field {
                        schema: Schema::Null,
                        required: false
                    }
                ),
                (
                    "flag".into(),
                    Field {
                        schema: Schema::Bool,
                        required: true
                    }
                ),
                (
                    "count".into(),
                    Field {
                        schema: Schema::Int,
                        required: true
                    }
                ),
                (
                    "ratio".into(),
                    Field {
                        schema: Schema::Float,
                        required: false
                    }
                ),
                (
                    "title".into(),
                    Field {
                        schema: Schema::Text,
                        required: true
                    }
                ),
                (
                    "tags".into(),
                    Field {
                        schema: Schema::List(Box::new(Schema::Text)),
                        required: false
                    }
                ),
            ]),
        }
    );
}

#[test]
fn rejects_unknown_schema_keys_and_missing_required() {
    let unknown = "type: object\nextra: 1\nfields: {}\n";
    let err = parse_schema(unknown, "s.yaml").unwrap_err();
    assert!(
        err.contains("s.yaml") && err.contains("extra"),
        "err: {err}"
    );

    let missing_req = "type: object\nfields:\n  x:\n    schema: text\n";
    let err = parse_schema(missing_req, "s2.yaml").unwrap_err();
    assert!(
        err.contains("s2.yaml") && err.contains("required"),
        "err: {err}"
    );
}
