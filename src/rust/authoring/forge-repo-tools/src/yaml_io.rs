//! Deterministic YAML serialization and strict duplicate-key-rejecting YAML loading
//! (port of `yaml_io.py` backed by `serde_yaml_ng`).

use crate::error::RepoToolError;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

/// Strictly parse a single YAML document into a JSON `Value`, rejecting duplicate mapping keys,
/// empty documents, and invalid syntax.
pub fn load_yaml_strict(text: &str) -> Result<Value, RepoToolError> {
    if text.trim().is_empty() {
        return Err(RepoToolError::Parse("YAML document is empty".into()));
    }
    let deserializer = serde_yaml_ng::Deserializer::from_str(text);
    let mut docs = deserializer.into_iter();
    let first = docs
        .next()
        .ok_or_else(|| RepoToolError::Parse("YAML document is empty".into()))?;
    let val = StrictYamlSeed
        .deserialize(first)
        .map_err(|e| RepoToolError::Parse(e.to_string()))?;
    if docs.next().is_some() {
        return Err(RepoToolError::Parse(
            "multiple YAML documents are not supported".into(),
        ));
    }
    if val.is_null() {
        return Err(RepoToolError::Parse("YAML document is empty".into()));
    }
    Ok(val)
}

/// Strictly parse a single JSON document into a `Value`, rejecting duplicate object keys,
/// trailing tokens, empty documents, and invalid syntax.
pub fn load_json_strict(text: &str) -> Result<Value, RepoToolError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(RepoToolError::Parse("JSON document is empty".into()));
    }
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let val = StrictYamlSeed
        .deserialize(&mut de)
        .map_err(|e| RepoToolError::Parse(format!("invalid JSON document: {e}")))?;
    de.end()
        .map_err(|e| RepoToolError::Parse(format!("invalid JSON document: {e}")))?;
    Ok(val)
}

/// Deterministically serialize a `Value` to YAML with trailing newline.
pub fn dump_yaml(value: &Value) -> Result<String, RepoToolError> {
    let mut out =
        serde_yaml_ng::to_string(value).map_err(|e| RepoToolError::Parse(e.to_string()))?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

struct StrictYamlSeed;

impl<'de> DeserializeSeed<'de> for StrictYamlSeed {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(StrictYamlVisitor)
    }
}

struct StrictYamlVisitor;

impl<'de> Visitor<'de> for StrictYamlVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a YAML value without duplicate mapping keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Value::Number(Number::from(v)))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Value::Number(Number::from(v)))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| de::Error::custom("non-finite float in YAML"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Value::String(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Value::String(v))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut items = Vec::new();
        while let Some(elem) = seq.next_element_seed(StrictYamlSeed)? {
            items.push(elem);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut obj = Map::new();
        while let Some(key_val) = map.next_key_seed(StrictYamlSeed)? {
            let key = match key_val {
                Value::String(s) => s,
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                Value::Null => "null".to_string(),
                other => {
                    return Err(de::Error::custom(format!(
                        "unsupported non-scalar YAML mapping key: {other}"
                    )));
                }
            };
            if obj.contains_key(&key) {
                return Err(de::Error::custom(format!(
                    "duplicate YAML mapping key '{key}'"
                )));
            }
            let val = map.next_value_seed(StrictYamlSeed)?;
            obj.insert(key, val);
        }
        Ok(Value::Object(obj))
    }
}

#[cfg(test)]
#[path = "yaml_io_test.rs"]
mod tests;
