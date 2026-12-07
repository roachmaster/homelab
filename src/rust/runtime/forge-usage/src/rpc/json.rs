//! Strict JSON parsing for metadata payloads.

use serde_json::{Map, Value};

/// Strict JSON: duplicate object keys and non-JSON constants are
/// rejected (the Python object_pairs_hook / parse_constant pair).
pub fn parse_strict_json(bytes: &[u8]) -> Option<Value> {
    use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};

    struct StrictValue(Value);

    struct StrictVisitor;

    impl<'de> Visitor<'de> for StrictVisitor {
        type Value = StrictValue;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON value without duplicate keys")
        }

        fn visit_bool<E>(self, value: bool) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::Bool(value)))
        }

        fn visit_i64<E>(self, value: i64) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::from(value)))
        }

        fn visit_u64<E>(self, value: u64) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::from(value)))
        }

        fn visit_f64<E>(self, value: f64) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::from(value)))
        }

        fn visit_str<E>(self, value: &str) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::String(value.to_string())))
        }

        fn visit_string<E>(self, value: String) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::String(value)))
        }

        fn visit_none<E>(self) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::Null))
        }

        fn visit_unit<E>(self) -> Result<StrictValue, E> {
            Ok(StrictValue(Value::Null))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<StrictValue, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element::<StrictValue>()? {
                items.push(item.0);
            }
            Ok(StrictValue(Value::Array(items)))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<StrictValue, A::Error> {
            let mut object = Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if object.contains_key(&key) {
                    return Err(A::Error::custom("duplicate metadata key"));
                }
                let value = map.next_value::<StrictValue>()?;
                object.insert(key, value.0);
            }
            Ok(StrictValue(Value::Object(object)))
        }
    }

    impl<'de> serde::Deserialize<'de> for StrictValue {
        fn deserialize<D>(deserializer: D) -> Result<StrictValue, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            deserializer.deserialize_any(StrictVisitor)
        }
    }

    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let value = <StrictValue as serde::Deserialize>::deserialize(&mut deserializer).ok()?;
    deserializer.end().ok()?;
    Some(value.0)
}
