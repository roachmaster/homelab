//! Common wire contract for authenticated Forge command adapters.

use serde::{de, de::DeserializeOwned, Deserialize, Deserializer};
use serde_json::Value;

pub(crate) const PATH: &str = "/forge/v1/dispatch";
pub(crate) const BODY_LIMIT: usize = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRequest<T> {
    payload: T,
}

pub(crate) fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, ()> {
    // Serde's struct decoder accepts positional arrays. The wire contract
    // requires objects. Decode the original bytes to reject duplicate fields.
    let wire: Value = serde_json::from_slice(body).map_err(|_| ())?;
    if !wire.get("payload").is_some_and(Value::is_object) {
        return Err(());
    }
    serde_json::from_slice::<WireRequest<T>>(body)
        .map(|request| request.payload)
        .map_err(|_| ())
}

/// Decode a JSON object while retaining the target's duplicate-field checks.
pub(crate) fn object<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct ObjectVisitor<T>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for ObjectVisitor<T> {
        type Value = T;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<M: de::MapAccess<'de>>(self, fields: M) -> Result<T, M::Error> {
            T::deserialize(de::value::MapAccessDeserializer::new(fields))
        }
    }

    deserializer.deserialize_map(ObjectVisitor(std::marker::PhantomData))
}

pub(crate) fn object_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
    struct Item<T>(#[serde(deserialize_with = "object")] T);

    Ok(Vec::<Item<T>>::deserialize(deserializer)?
        .into_iter()
        .map(|item| item.0)
        .collect())
}
