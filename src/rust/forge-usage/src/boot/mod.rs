//! Standard `boot` module for `forge-usage`.
//!
//! Owns `STORE_BINDING` (`forge.usage.store`), exposes `COLLECTOR_BINDING`,
//! `PROVIDER_BINDING`, and `RPC_BINDING`, validates pure startup `Config`,
//! wraps usage filesystem/store/RPC/provider boundaries behind `IoClient` ports
//! and 2-stage recipes, and exports in-memory doubles under `boot::memory`.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::rpc::ProviderFailure;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::Value;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

pub const GROUP_ID: &str = "forge.usage";
pub const COLLECTOR_BINDING: &str = "forge.usage.collector";
pub const PROVIDER_BINDING: &str = "forge.usage.provider";
pub const RPC_BINDING: &str = "forge.usage.rpc";

/// Upstream store binding owned by `forge-usage` and provided by `forge-postgres`
/// (or `boot::memory` in tests).
pub const STORE_BINDING: &str = "forge.usage.store";

/// Prepared filesystem request covering `collector.rs` and `muse_process.rs` file reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsageFsRequest {
    ReadBytes(PathBuf),
    Exists(PathBuf),
}

/// Typed outcome from a `UsageFsRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsageFsResponse {
    Bytes(Vec<u8>),
    Exists(bool),
}

/// Production filesystem `IoClient` rooted at the usage metadata root.
#[derive(Clone, Debug)]
pub struct SystemUsageFs {
    metadata_root: PathBuf,
}

impl SystemUsageFs {
    pub fn new(metadata_root: PathBuf) -> Self {
        Self { metadata_root }
    }

    pub fn metadata_root(&self) -> &std::path::Path {
        &self.metadata_root
    }
}

impl IoClient for SystemUsageFs {
    type Request = UsageFsRequest;
    type Response = UsageFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            UsageFsRequest::ReadBytes(path) => std::fs::read(&path)
                .map(UsageFsResponse::Bytes)
                .map_err(|err| BootError::Construction(format!("read {}: {err}", path.display()))),
            UsageFsRequest::Exists(path) => Ok(UsageFsResponse::Exists(path.exists())),
        }
    }
}

/// Prepared usage store operation over the `IoClient` seam.
#[derive(Clone, Debug, PartialEq)]
pub enum UsageStoreRequest {
    Ping,
    RecordSnapshot { provider: String, payload: Value },
    LatestSnapshot { provider: String },
}

/// Typed usage store outcome.
#[derive(Clone, Debug, PartialEq)]
pub enum UsageStoreResponse {
    Ready,
    Recorded,
    Snapshot(Option<Value>),
}

/// Prepared metadata RPC request covering Codex/Muse provider allowance reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageRpcRequest {
    pub provider: String,
    pub account: String,
    pub timeout_secs: u64,
}

/// Typed metadata RPC response.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRpcResponse {
    pub payload: Value,
}

/// Pure startup configuration for `forge-usage`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub owner: String,
    pub metadata_root: PathBuf,
    pub rpc_timeout_secs: u64,
    pub poll_interval_secs: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            owner: "leonardo".to_string(),
            metadata_root: PathBuf::from("/var/lib/forge/usage"),
            rpc_timeout_secs: 15,
            poll_interval_secs: 60,
        }
    }
}

impl Config {
    pub fn new(owner: impl Into<String>, metadata_root: impl Into<PathBuf>) -> Self {
        Self {
            owner: owner.into(),
            metadata_root: metadata_root.into(),
            ..Self::default()
        }
    }

    /// Pure validation: checks owner, path, and timing invariants without I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        if self.owner.trim().is_empty() {
            return Err(BootError::Configuration("owner must not be empty".into()));
        }
        if !self.metadata_root.is_absolute()
            || self.metadata_root.as_os_str().is_empty()
            || self
                .metadata_root
                .components()
                .any(|c| c == Component::ParentDir)
        {
            return Err(BootError::Configuration(
                "metadata_root must be an absolute path without parent segments".into(),
            ));
        }
        if !(1..=120).contains(&self.rpc_timeout_secs) {
            return Err(BootError::Configuration(
                "rpc_timeout_secs must be within 1..=120".into(),
            ));
        }
        if !(1..=3600).contains(&self.poll_interval_secs) {
            return Err(BootError::Configuration(
                "poll_interval_secs must be within 1..=3600".into(),
            ));
        }
        Ok(())
    }
}

/// Typed startup error preserving configuration, registration, and construction failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "usage configuration error: {msg}"),
            Self::Registration(err) => write!(f, "usage registration error: {err}"),
            Self::Construction(msg) => write!(f, "usage construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}

/// Repeatable `Factory` for `SystemUsageFs`.
///
/// Validates `metadata_root` exists as a real directory only at `create()`.
#[derive(Clone, Debug)]
pub struct UsageFsFactory {
    metadata_root: PathBuf,
}

impl Factory<SystemUsageFs> for UsageFsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemUsageFs, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.metadata_root).map_err(|err| {
            BootError::Construction(format!(
                "metadata_root {} unavailable: {err}",
                self.metadata_root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "metadata_root {} must be a real directory",
                self.metadata_root.display()
            )));
        }
        Ok(SystemUsageFs::new(self.metadata_root.clone()))
    }
}

/// Bound collector handle uniting the upstream store and metadata RPC `IoClient` ports.
#[derive(Clone, Debug)]
pub struct CollectorHandle<S, R> {
    pub owner: String,
    pub store: S,
    pub rpc: R,
    pub rpc_timeout_secs: u64,
}

impl<S, R> CollectorHandle<S, R>
where
    S: IoClient<Request = UsageStoreRequest, Response = UsageStoreResponse, Error = BootError>,
    R: IoClient<Request = UsageRpcRequest, Response = UsageRpcResponse, Error = ProviderFailure>,
{
    /// Fetch metadata for `provider`/`account` via RPC and persist the snapshot into `store`.
    pub fn collect_once(&self, provider: &str, account: &str) -> Result<Value, BootError> {
        let resp = self
            .rpc
            .execute(UsageRpcRequest {
                provider: provider.to_string(),
                account: account.to_string(),
                timeout_secs: self.rpc_timeout_secs,
            })
            .map_err(|err| BootError::Construction(err.to_string()))?;
        self.store.execute(UsageStoreRequest::RecordSnapshot {
            provider: provider.to_string(),
            payload: resp.payload.clone(),
        })?;
        Ok(resp.payload)
    }
}

/// 2-stage recipe for `CollectorHandle`; bound post-freeze to upstream store and RPC clients.
#[derive(Clone, Debug)]
pub struct CollectorRecipe {
    owner: String,
    rpc_timeout_secs: u64,
}

impl CollectorRecipe {
    pub fn bind<S, R>(self, store: S, rpc: R) -> CollectorFactory<S, R>
    where
        S: IoClient<Request = UsageStoreRequest, Response = UsageStoreResponse, Error = BootError>
            + Clone,
        R: IoClient<
                Request = UsageRpcRequest,
                Response = UsageRpcResponse,
                Error = ProviderFailure,
            > + Clone,
    {
        CollectorFactory {
            owner: self.owner,
            rpc_timeout_secs: self.rpc_timeout_secs,
            store,
            rpc,
        }
    }
}

/// Repeatable `Factory` producing `CollectorHandle<S, R>` after store readiness check.
#[derive(Clone, Debug)]
pub struct CollectorFactory<S, R> {
    owner: String,
    rpc_timeout_secs: u64,
    store: S,
    rpc: R,
}

impl<S, R> Factory<CollectorHandle<S, R>> for CollectorFactory<S, R>
where
    S: IoClient<Request = UsageStoreRequest, Response = UsageStoreResponse, Error = BootError>
        + Clone,
    R: IoClient<Request = UsageRpcRequest, Response = UsageRpcResponse, Error = ProviderFailure>
        + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<CollectorHandle<S, R>, Self::Error> {
        self.store.execute(UsageStoreRequest::Ping)?;
        Ok(CollectorHandle {
            owner: self.owner.clone(),
            store: self.store.clone(),
            rpc: self.rpc.clone(),
            rpc_timeout_secs: self.rpc_timeout_secs,
        })
    }
}

/// Generic repeatable `Factory` for caller-injected `IoClient` doubles.
#[derive(Clone, Debug)]
pub struct InjectedFactory<T> {
    value: T,
}

impl<T: Clone> Factory<T> for InjectedFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.value.clone())
    }
}

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub fs: UsageFsFactory,
    pub collector: CollectorRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F, S, R> {
    pub fs: InjectedFactory<F>,
    pub rpc: InjectedFactory<R>,
    pub collector: CollectorFactory<S, R>,
}

/// Effect-free production registrar for `forge-usage` (`requires: [STORE_BINDING]`).
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[COLLECTOR_BINDING, PROVIDER_BINDING, RPC_BINDING],
        &[STORE_BINDING],
        Factories {
            fs: UsageFsFactory {
                metadata_root: config.metadata_root,
            },
            collector: CollectorRecipe {
                owner: config.owner,
                rpc_timeout_secs: config.rpc_timeout_secs,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected FS, store, and RPC doubles.
pub fn register_with<F, S, R>(
    config: Config,
    fs: F,
    store: S,
    rpc: R,
) -> Result<PreparedGroup<GenericFactories<F, S, R>>, BootError>
where
    F: IoClient<Request = UsageFsRequest, Response = UsageFsResponse, Error = BootError> + Clone,
    S: IoClient<Request = UsageStoreRequest, Response = UsageStoreResponse, Error = BootError>
        + Clone,
    R: IoClient<Request = UsageRpcRequest, Response = UsageRpcResponse, Error = ProviderFailure>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[COLLECTOR_BINDING, PROVIDER_BINDING, RPC_BINDING],
        &[],
        GenericFactories {
            fs: InjectedFactory { value: fs },
            rpc: InjectedFactory { value: rpc.clone() },
            collector: CollectorFactory {
                owner: config.owner,
                rpc_timeout_secs: config.rpc_timeout_secs,
                store,
                rpc,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{FakeUsageRpc, FakeUsageStore, MemorySeed, MemoryUsageFs};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use serde_json::json;

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config::new("", "/var/lib/forge/usage");
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config::new("leonardo", "/nonexistent/forge-usage-boot-test");
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .register(group)
            .unwrap()
            .freeze()
            .unwrap();
        let (((), _up), f) = frozen.into_factories();
        assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .register(register(Config::default()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(Config::default()).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 2);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.usage.conflict", &[COLLECTOR_BINDING], &[], ()).unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: COLLECTOR_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 2);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let missing = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing store binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, binding }
                if group == GROUP_ID && binding == STORE_BINDING
        ));

        let misordered = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered store group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let store = FakeUsageStore::new();
        let rpc = FakeUsageRpc::returning(json!({"remaining_percent": 82}));
        let fs = MemoryUsageFs::new();
        fs.seed("/var/lib/forge/usage/meta.json", b"{}");

        let frozen = Registry::new()
            .register(
                memory::register(MemorySeed {
                    store: store.clone(),
                    rpc: rpc.clone(),
                    fs: fs.clone(),
                })
                .unwrap(),
            )
            .unwrap()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let (((), up), usage_f) = frozen.into_factories();
        let bound = usage_f
            .collector
            .bind(up.store.create().unwrap(), up.rpc.create().unwrap());
        let collector_prov = Singleton::new(bound.create().unwrap());
        let payload = collector_prov
            .acquire()
            .unwrap()
            .collect_once("codex", "default")
            .unwrap();
        assert_eq!(payload["remaining_percent"], 82);

        let stored = store
            .execute(UsageStoreRequest::LatestSnapshot {
                provider: "codex".into(),
            })
            .unwrap();
        assert!(matches!(
            stored,
            UsageStoreResponse::Snapshot(Some(v)) if v["remaining_percent"] == 82
        ));

        // Also exercise register_with uniform Factory<T> bundle.
        let single = Registry::new()
            .register(register_with(Config::default(), fs, store, rpc).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), gf) = single.into_factories();
        let fs_prov = Transient::new(gf.fs);
        assert_eq!(
            fs_prov
                .acquire()
                .unwrap()
                .execute(UsageFsRequest::Exists(PathBuf::from(
                    "/var/lib/forge/usage/meta.json"
                )))
                .unwrap(),
            UsageFsResponse::Exists(true)
        );
    }
}
