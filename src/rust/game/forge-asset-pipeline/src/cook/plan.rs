//! Stable asset identities and the title-supplied rules for an atlas generation.
use crate::{canonical_json_bytes, CookError};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Stable, path-independent identifier used as a manifest key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct AssetId(String);

impl AssetId {
    pub fn is_valid(name: &str) -> bool {
        let bytes = name.as_bytes();
        (1..=64).contains(&bytes.len())
            && bytes[0].is_ascii_lowercase()
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    }

    pub fn new(name: &str) -> Result<Self, CookError> {
        if !Self::is_valid(name) {
            return Err(CookError::Config(format!("invalid asset ID: {name}")));
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Atlas and backing image identifiers are independent of the exported file names.
#[derive(Clone, Copy, Debug)]
pub struct AtlasSpec<'a> {
    pub id: &'a str,
    pub image_id: &'a str,
    pub scale: u32,
}

/// Game rules interpret authored levels and may attach metadata to their cooked bytes.
pub trait CookProfile {
    fn read_level(
        &self,
        raw: &str,
        file: &str,
        stem: &str,
    ) -> Result<Map<String, Value>, CookError>;

    fn prepare_recipe(&self, _recipe: &mut Value) -> Result<Map<String, Value>, CookError> {
        Ok(Map::new())
    }

    fn atlas_fields(&self, _atlas: &Value) -> Result<Map<String, Value>, CookError> {
        Ok(Map::new())
    }

    fn cache_settings(&self) -> Map<String, Value> {
        Map::new()
    }
}

pub struct CookPlan<'a> {
    pub atlas: AtlasSpec<'a>,
    pub format_version: &'a str,
    pub profile: &'a dyn CookProfile,
}

/// Versioned published inventory, sorted by stable asset identity.
#[derive(Debug, Serialize)]
pub struct AssetManifest {
    version: u8,
    pub entries: BTreeMap<AssetId, Value>,
}

impl AssetManifest {
    pub fn new() -> Self {
        Self {
            version: 1,
            entries: BTreeMap::new(),
        }
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>, CookError> {
        let value = serde_json::to_value(self).map_err(|e| CookError::Level(e.to_string()))?;
        Ok(canonical_json_bytes(&value))
    }
}

impl Default for AssetManifest {
    fn default() -> Self {
        Self::new()
    }
}
