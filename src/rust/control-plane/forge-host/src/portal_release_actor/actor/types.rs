//! Actor handles, injected I/O callbacks, and the JSON helpers shared by the state machine.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::portal_release_actor::config::ActorConfig;
use crate::portal_release_actor::system::{ProbeFactory, SystemPort};

pub type ReadFn = Arc<dyn Fn(&Path, usize) -> Result<Vec<u8>, String> + Send + Sync>;
pub type WriteFn = Arc<dyn Fn(&Path, &[u8], u32, u32) -> Result<(), String> + Send + Sync>;
pub type PublicDirFn = Arc<dyn Fn(&Path, &Path) -> Result<(), String> + Send + Sync>;

pub(crate) struct ReceiptEvidence {
    pub(super) health: bool,
    pub(super) rollback: bool,
    pub(super) entry: bool,
}

pub fn is_canonical_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase(),
        })
}

pub(crate) fn get_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub(crate) fn map_of(value: &Value) -> Map<String, Value> {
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
    pub(crate) authority: Option<Value>,
}

/// ActorFactory: the configuration path is fixed.
pub struct ActorFactory {
    pub config_path: PathBuf,
}
