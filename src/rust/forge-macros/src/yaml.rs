use forge_template::{Field, Schema, Value};
use serde_yaml_ng::{Mapping, Value as YamlValue};
use std::collections::BTreeMap;

/// Parse YAML data source into `forge_template::Value`.
pub(crate) fn parse_value(source: &str, file: &str) -> Result<Value, String> {
    let raw: YamlValue =
        serde_yaml_ng::from_str(source).map_err(|e| format!("{file}: YAML parse error: {e}"))?;
    convert_value(raw, file, "$")
}

/// Parse YAML schema source into `forge_template::Schema`.
pub(crate) fn parse_schema(source: &str, file: &str) -> Result<Schema, String> {
    let raw: YamlValue = serde_yaml_ng::from_str(source)
        .map_err(|e| format!("{file}: schema YAML parse error: {e}"))?;
    convert_schema(raw, file, "$")
}

fn convert_value(raw: YamlValue, file: &str, at: &str) -> Result<Value, String> {
    match raw {
        YamlValue::Null => Ok(Value::Null),
        YamlValue::Bool(b) => Ok(Value::Bool(b)),
        YamlValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(Value::Int(i))
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u)
                    .map(Value::Int)
                    .map_err(|_| format!("{file}: integer out of i64 range at `{at}`: {u}"))
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() {
                    Ok(Value::Float(f))
                } else {
                    Err(format!("{file}: non-finite float at `{at}`"))
                }
            } else {
                Err(format!("{file}: unsupported numeric value at `{at}`"))
            }
        }
        YamlValue::String(s) => Ok(Value::Text(s)),
        YamlValue::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (idx, item) in items.into_iter().enumerate() {
                out.push(convert_value(item, file, &format!("{at}[{idx}]"))?);
            }
            Ok(Value::List(out))
        }
        YamlValue::Mapping(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                let key = expect_string_key(k, file, at)?;
                if out.contains_key(&key) {
                    return Err(format!("{file}: duplicate key `{key}` at `{at}`"));
                }
                let child = convert_value(v, file, &format!("{at}.{key}"))?;
                out.insert(key, child);
            }
            Ok(Value::Object(out))
        }
        YamlValue::Tagged(tagged) => Err(format!(
            "{file}: unsupported YAML tag `{}` at `{at}`",
            tagged.tag
        )),
    }
}

fn convert_schema(raw: YamlValue, file: &str, at: &str) -> Result<Schema, String> {
    match raw {
        YamlValue::String(kind) => scalar_schema(&kind, file, at),
        YamlValue::Mapping(map) => convert_schema_mapping(map, file, at),
        YamlValue::Null => Err(format!(
            "{file}: expected schema type string or mapping at `{at}`, found empty/null value (quote \"null\" for Schema::Null)"
        )),
        other => Err(format!(
            "{file}: expected schema type string or mapping at `{at}`, found {}",
            yaml_kind(&other)
        )),
    }
}

fn scalar_schema(kind: &str, file: &str, at: &str) -> Result<Schema, String> {
    match kind {
        "null" => Ok(Schema::Null),
        "bool" => Ok(Schema::Bool),
        "int" => Ok(Schema::Int),
        "float" => Ok(Schema::Float),
        "text" => Ok(Schema::Text),
        other => Err(format!(
            "{file}: unknown schema type `{other}` at `{at}` (expected null, bool, int, float, text, list, or object)"
        )),
    }
}

fn convert_schema_mapping(map: Mapping, file: &str, at: &str) -> Result<Schema, String> {
    let mut entries = mapping_to_btree(map, file, at)?;
    let kind_val = entries
        .remove("type")
        .ok_or_else(|| format!("{file}: missing `type` key in schema at `{at}`"))?;
    let YamlValue::String(kind) = kind_val else {
        return Err(format!("{file}: schema `type` at `{at}` must be a string"));
    };

    match kind.as_str() {
        "null" | "bool" | "int" | "float" | "text" => {
            reject_extra_keys(&entries, file, at)?;
            scalar_schema(&kind, file, at)
        }
        "list" => {
            let item_val = entries
                .remove("item")
                .ok_or_else(|| format!("{file}: missing `item` key in list schema at `{at}`"))?;
            reject_extra_keys(&entries, file, at)?;
            let item = convert_schema(item_val, file, &format!("{at}[]"))?;
            Ok(Schema::List(Box::new(item)))
        }
        "object" => {
            let fields_val = entries.remove("fields").ok_or_else(|| {
                format!("{file}: missing `fields` key in object schema at `{at}`")
            })?;
            let allow_unknown = match entries.remove("allow_unknown") {
                Some(YamlValue::Bool(b)) => b,
                Some(other) => {
                    return Err(format!(
                        "{file}: `allow_unknown` at `{at}` must be a bool, found {}",
                        yaml_kind(&other)
                    ))
                }
                None => false,
            };
            reject_extra_keys(&entries, file, at)?;
            let YamlValue::Mapping(fields_map) = fields_val else {
                return Err(format!(
                    "{file}: `fields` at `{at}` must be a mapping, found {}",
                    yaml_kind(&fields_val)
                ));
            };
            let fields_at = format!("{at}.fields");
            let field_entries = mapping_to_btree(fields_map, file, &fields_at)?;
            let mut fields = BTreeMap::new();
            for (name, field_val) in field_entries {
                let field_at = format!("{at}.{name}");
                let field = convert_field(field_val, file, &field_at)?;
                fields.insert(name, field);
            }
            Ok(Schema::Object {
                fields,
                allow_unknown,
            })
        }
        other => Err(format!(
            "{file}: unknown schema `type` `{other}` at `{at}` (expected null, bool, int, float, text, list, or object)"
        )),
    }
}

fn convert_field(raw: YamlValue, file: &str, at: &str) -> Result<Field, String> {
    let YamlValue::Mapping(map) = raw else {
        return Err(format!(
            "{file}: field definition at `{at}` must be a mapping with `schema` and `required`, found {}",
            yaml_kind(&raw)
        ));
    };
    let mut entries = mapping_to_btree(map, file, at)?;
    let schema_val = entries
        .remove("schema")
        .ok_or_else(|| format!("{file}: missing `schema` key on field at `{at}`"))?;
    let required_val = entries
        .remove("required")
        .ok_or_else(|| format!("{file}: missing `required` key on field at `{at}`"))?;
    reject_extra_keys(&entries, file, at)?;

    let YamlValue::Bool(required) = required_val else {
        return Err(format!(
            "{file}: `required` at `{at}` must be a bool, found {}",
            yaml_kind(&required_val)
        ));
    };
    let schema = convert_schema(schema_val, file, &format!("{at}.schema"))?;
    Ok(Field { schema, required })
}

fn mapping_to_btree(
    map: Mapping,
    file: &str,
    at: &str,
) -> Result<BTreeMap<String, YamlValue>, String> {
    let mut out = BTreeMap::new();
    for (k, v) in map {
        let key = expect_string_key(k, file, at)?;
        if out.contains_key(&key) {
            return Err(format!("{file}: duplicate key `{key}` at `{at}`"));
        }
        out.insert(key, v);
    }
    Ok(out)
}

fn expect_string_key(key: YamlValue, file: &str, at: &str) -> Result<String, String> {
    match key {
        YamlValue::String(s) => Ok(s),
        other => Err(format!(
            "{file}: expected string mapping key at `{at}`, found {}",
            yaml_kind(&other)
        )),
    }
}

fn reject_extra_keys(
    remaining: &BTreeMap<String, YamlValue>,
    file: &str,
    at: &str,
) -> Result<(), String> {
    if let Some(first) = remaining.keys().next() {
        return Err(format!("{file}: unknown schema key `{first}` at `{at}`"));
    }
    Ok(())
}

fn yaml_kind(v: &YamlValue) -> &'static str {
    match v {
        YamlValue::Null => "null",
        YamlValue::Bool(_) => "bool",
        YamlValue::Number(_) => "number",
        YamlValue::String(_) => "string",
        YamlValue::Sequence(_) => "sequence",
        YamlValue::Mapping(_) => "mapping",
        YamlValue::Tagged(_) => "tagged value",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
