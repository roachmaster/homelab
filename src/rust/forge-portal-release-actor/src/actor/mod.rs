//! The release state machine (PortalReleaseActor + ActorFactory in
//! portal_release_actor.py). State, plans and jobs are JSON values,
//! exactly as the durable state.json holds them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::config::ActorConfig;
use crate::system::{ProbeFactory, SystemPort};

#[cfg(test)]
#[allow(unused_imports)]
use crate::config::{
    artifact_commands_for_profile, canonical, decode, main_checks, sha, v3_main_phases, CORE,
};
#[cfg(test)]
#[allow(unused_imports)]
use serde_json::json;
#[cfg(test)]
#[allow(unused_imports)]
use std::os::unix::fs::PermissionsExt;

pub type ReadFn = Arc<dyn Fn(&Path, usize) -> Result<Vec<u8>, String> + Send + Sync>;
pub type WriteFn = Arc<dyn Fn(&Path, &[u8], u32, u32) -> Result<(), String> + Send + Sync>;
pub type PublicDirFn = Arc<dyn Fn(&Path, &Path) -> Result<(), String> + Send + Sync>;

pub(super) struct ReceiptEvidence {
    health: bool,
    rollback: bool,
    entry: bool,
}

pub fn is_canonical_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase(),
        })
}

pub(super) fn get_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub(super) fn map_of(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

pub struct PortalReleaseActor {
    pub config: ActorConfig,
    pub system: Box<dyn SystemPort>,
    pub read: ReadFn,
    pub write: WriteFn,
    pub probe_factory: ProbeFactory,
    pub public_directory: Option<PublicDirFn>,
    pub clock: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub monotonic: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub sleep: Arc<dyn Fn(f64) + Send + Sync>,
    pub(super) authority: Option<Value>,
}

/// ActorFactory: the configuration path is fixed.
pub struct ActorFactory {
    pub config_path: PathBuf,
}

mod main_proof;
mod ops;
mod stages;

#[cfg(test)]
#[path = "../actor_test.rs"]
mod tests;
