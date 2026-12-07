use super::helpers::expect_string_key;
use forge_template::Value;
use serde_yaml_ng::Value as YamlValue;
use std::collections::BTreeMap;

/// Parse YAML data source into `forge_template::Value`.
pub(crate) fn parse_value(source: &str, file: &str) -> Result<Value, String> {
    let raw: YamlValue =
        serde_yaml_ng::from_str(source).map_err(|e| format!("{file}: YAML parse error: {e}"))?;
    convert_value(raw, file, "$")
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
