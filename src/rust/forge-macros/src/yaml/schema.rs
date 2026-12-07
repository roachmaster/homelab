use super::helpers::{mapping_to_btree, reject_extra_keys, yaml_kind};
use forge_template::{Field, Schema};
use serde_yaml_ng::{Mapping, Value as YamlValue};
use std::collections::BTreeMap;

/// Parse YAML schema source into `forge_template::Schema`.
pub(crate) fn parse_schema(source: &str, file: &str) -> Result<Schema, String> {
    let raw: YamlValue = serde_yaml_ng::from_str(source)
        .map_err(|e| format!("{file}: schema YAML parse error: {e}"))?;
    convert_schema(raw, file, "$")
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
