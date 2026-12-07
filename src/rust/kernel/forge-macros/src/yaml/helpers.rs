use serde_yaml_ng::{Mapping, Value as YamlValue};
use std::collections::BTreeMap;

pub(super) fn mapping_to_btree(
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

pub(super) fn expect_string_key(key: YamlValue, file: &str, at: &str) -> Result<String, String> {
    match key {
        YamlValue::String(s) => Ok(s),
        other => Err(format!(
            "{file}: expected string mapping key at `{at}`, found {}",
            yaml_kind(&other)
        )),
    }
}

pub(super) fn reject_extra_keys(
    remaining: &BTreeMap<String, YamlValue>,
    file: &str,
    at: &str,
) -> Result<(), String> {
    if let Some(first) = remaining.keys().next() {
        return Err(format!("{file}: unknown schema key `{first}` at `{at}`"));
    }
    Ok(())
}

pub(super) fn yaml_kind(v: &YamlValue) -> &'static str {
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
