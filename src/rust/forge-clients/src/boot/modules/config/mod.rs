//! Boot-time environment selection configuration (`FacadeConfig`, `CoreMode`, `FacadeError`).

#[cfg(all(feature = "process", any(test, feature = "test-doubles")))]
use crate::process::boot::memory::MemoryProcessClient;
#[cfg(feature = "process")]
use crate::process::{self, ProcessSpyRecorder};

#[cfg(all(feature = "process", not(any(test, feature = "test-doubles"))))]
type ProcessMemoryPlaceholder = std::convert::Infallible;

/// Underlying core wrapped by [`CoreMode::Spy`] (`Production` configuration or `Memory` double).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpyInner<ProdCfg, Mem> {
    Production(ProdCfg),
    #[cfg(any(test, feature = "test-doubles"))]
    Memory(Mem),
    #[cfg(not(any(test, feature = "test-doubles")))]
    #[doc(hidden)]
    _MemoryDisabled(std::convert::Infallible, std::marker::PhantomData<Mem>),
}

/// Boot-time core selection per client capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreMode<ProdCfg, Mem, Rec> {
    Production(ProdCfg),
    #[cfg(any(test, feature = "test-doubles"))]
    Memory(Mem),
    Spy {
        inner: SpyInner<ProdCfg, Mem>,
        recorder: Rec,
    },
    #[cfg(not(any(test, feature = "test-doubles")))]
    #[doc(hidden)]
    _MemoryDisabled(std::convert::Infallible, std::marker::PhantomData<Mem>),
}

impl<ProdCfg, Mem, Rec> CoreMode<ProdCfg, Mem, Rec> {
    pub fn production(config: ProdCfg) -> Self {
        Self::Production(config)
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: Mem) -> Self {
        Self::Memory(double)
    }

    pub fn spy_production(config: ProdCfg, recorder: Rec) -> Self {
        Self::Spy {
            inner: SpyInner::Production(config),
            recorder,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(double: Mem, recorder: Rec) -> Self {
        Self::Spy {
            inner: SpyInner::Memory(double),
            recorder,
        }
    }
}

/// Core selection for the `process` client.
#[cfg(all(feature = "process", any(test, feature = "test-doubles")))]
pub type ProcessCoreMode = CoreMode<process::Config, MemoryProcessClient, ProcessSpyRecorder>;

/// Core selection for the `process` client.
#[cfg(all(feature = "process", not(any(test, feature = "test-doubles"))))]
pub type ProcessCoreMode = CoreMode<process::Config, ProcessMemoryPlaceholder, ProcessSpyRecorder>;

mod facade;
mod tool_configs_a;
mod tool_configs_b;

#[cfg(feature = "disk")]
pub use facade::DiskCoreMode;
#[cfg(feature = "node")]
pub use facade::NodeCoreMode;
pub use facade::{FacadeConfig, FacadeError};
#[cfg(feature = "cargo")]
pub use tool_configs_a::CargoConfig;
#[cfg(feature = "git")]
pub use tool_configs_a::GitConfig;
#[cfg(feature = "make")]
pub use tool_configs_a::MakeConfig;
#[cfg(feature = "nodejs")]
pub use tool_configs_a::NodeJsConfig;
#[cfg(feature = "pg")]
pub use tool_configs_a::PgConfig;
#[cfg(feature = "rclone")]
pub use tool_configs_a::RcloneConfig;
#[cfg(feature = "ssh")]
pub use tool_configs_a::SshConfig;
#[cfg(feature = "systemd")]
pub use tool_configs_a::SystemdConfig;
#[cfg(feature = "trunk")]
pub use tool_configs_a::TrunkConfig;
#[cfg(feature = "apt")]
pub use tool_configs_b::AptConfig;
#[cfg(feature = "fifo")]
pub use tool_configs_b::FifoConfig;
#[cfg(feature = "gh")]
pub use tool_configs_b::GhConfig;
#[cfg(feature = "gpg")]
pub use tool_configs_b::GpgConfig;
#[cfg(feature = "ip")]
pub use tool_configs_b::IpConfig;
#[cfg(feature = "kill")]
pub use tool_configs_b::KillConfig;
#[cfg(feature = "procps")]
pub use tool_configs_b::ProcpsConfig;
#[cfg(feature = "python")]
pub use tool_configs_b::PythonConfig;
#[cfg(feature = "rustc")]
pub use tool_configs_b::RustcConfig;
#[cfg(feature = "ss")]
pub use tool_configs_b::SsConfig;
#[cfg(feature = "uname")]
pub use tool_configs_b::UnameConfig;
