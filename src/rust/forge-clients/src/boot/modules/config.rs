//! Boot-time environment selection configuration (`FacadeConfig`, `CoreMode`, `FacadeError`).

use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

#[cfg(all(feature = "process", any(test, feature = "test-doubles")))]
use crate::process::boot::memory::MemoryProcessClient;
#[cfg(feature = "git")]
use crate::process::TeardownPolicy;
#[cfg(feature = "process")]
use crate::process::{self, ProcessSpyRecorder};

#[cfg(feature = "apt")]
use crate::apt::AptPolicy;
#[cfg(feature = "cargo")]
use crate::cargo::CargoPolicy;
#[cfg(feature = "fifo")]
use crate::fifo::FifoPolicy;
#[cfg(feature = "gh")]
use crate::gh::GhPolicy;
#[cfg(feature = "git")]
use crate::git::GitPolicy;
#[cfg(feature = "gpg")]
use crate::gpg::GpgPolicy;
#[cfg(feature = "ip")]
use crate::ip::IpPolicy;
#[cfg(feature = "kill")]
use crate::kill::KillPolicy;
#[cfg(feature = "make")]
use crate::make::MakePolicy;
#[cfg(feature = "nodejs")]
use crate::nodejs::NodeJsPolicy;
#[cfg(feature = "pg")]
use crate::pg::PgPolicy;
#[cfg(feature = "procps")]
use crate::procps::ProcpsPolicy;
#[cfg(feature = "python")]
use crate::python::PythonPolicy;
#[cfg(feature = "rclone")]
use crate::rclone::RclonePolicy;
#[cfg(feature = "rustc")]
use crate::rustc::RustcPolicy;
#[cfg(feature = "ss")]
use crate::ss::SsPolicy;
#[cfg(feature = "ssh")]
use crate::ssh::SshPolicy;
#[cfg(feature = "systemd")]
use crate::systemd::SystemdPolicy;
#[cfg(feature = "trunk")]
use crate::trunk::TrunkPolicy;
#[cfg(feature = "uname")]
use crate::uname::UnamePolicy;

#[cfg(all(feature = "disk", any(test, feature = "test-doubles")))]
use crate::disk::MemoryDiskClient;
#[cfg(feature = "disk")]
use crate::disk::{DiskConfig, DiskSpyRecorder};

#[cfg(all(feature = "node", any(test, feature = "test-doubles")))]
use crate::node::MemoryNodeClient;
#[cfg(feature = "node")]
use crate::node::{NodeConfig, NodeSpyRecorder};

#[cfg(all(feature = "process", not(any(test, feature = "test-doubles"))))]
type ProcessMemoryPlaceholder = std::convert::Infallible;
#[cfg(all(feature = "disk", not(any(test, feature = "test-doubles"))))]
type DiskMemoryPlaceholder = std::convert::Infallible;
#[cfg(all(feature = "node", not(any(test, feature = "test-doubles"))))]
type NodeMemoryPlaceholder = std::convert::Infallible;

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

#[cfg(feature = "git")]
#[derive(Clone, Debug)]
pub struct GitConfig {
    pub core: ProcessCoreMode,
    pub policy: GitPolicy,
}

#[cfg(feature = "git")]
impl GitConfig {
    pub fn production(process_config: process::Config, policy: GitPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), GitPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: GitPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: GitPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: GitPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "git")]
impl Default for GitConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "cargo")]
#[derive(Clone, Debug)]
pub struct CargoConfig {
    pub core: ProcessCoreMode,
    pub policy: CargoPolicy,
}

#[cfg(feature = "cargo")]
impl CargoConfig {
    pub fn production(process_config: process::Config, policy: CargoPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), CargoPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: CargoPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: CargoPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: CargoPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "cargo")]
impl Default for CargoConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "make")]
#[derive(Clone, Debug)]
pub struct MakeConfig {
    pub core: ProcessCoreMode,
    pub policy: MakePolicy,
}

#[cfg(feature = "make")]
impl MakeConfig {
    pub fn production(process_config: process::Config, policy: MakePolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), MakePolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: MakePolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: MakePolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: MakePolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "make")]
impl Default for MakeConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "nodejs")]
#[derive(Clone, Debug)]
pub struct NodeJsConfig {
    pub core: ProcessCoreMode,
    pub policy: NodeJsPolicy,
}

#[cfg(feature = "nodejs")]
impl NodeJsConfig {
    pub fn production(process_config: process::Config, policy: NodeJsPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), NodeJsPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: NodeJsPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: NodeJsPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: NodeJsPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "nodejs")]
impl Default for NodeJsConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "pg")]
#[derive(Clone, Debug)]
pub struct PgConfig {
    pub core: ProcessCoreMode,
    pub policy: PgPolicy,
}

#[cfg(feature = "pg")]
impl PgConfig {
    pub fn production(process_config: process::Config, policy: PgPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), PgPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: PgPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: PgPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: PgPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "pg")]
impl Default for PgConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "systemd")]
#[derive(Clone, Debug)]
pub struct SystemdConfig {
    pub core: ProcessCoreMode,
    pub policy: SystemdPolicy,
}

#[cfg(feature = "systemd")]
impl SystemdConfig {
    pub fn production(process_config: process::Config, policy: SystemdPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), SystemdPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: SystemdPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: SystemdPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: SystemdPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "systemd")]
impl Default for SystemdConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "ssh")]
#[derive(Clone, Debug)]
pub struct SshConfig {
    pub core: ProcessCoreMode,
    pub policy: SshPolicy,
}

#[cfg(feature = "ssh")]
impl SshConfig {
    pub fn production(process_config: process::Config, policy: SshPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), SshPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: SshPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: SshPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: SshPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "ssh")]
impl Default for SshConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "rclone")]
#[derive(Clone, Debug)]
pub struct RcloneConfig {
    pub core: ProcessCoreMode,
    pub policy: RclonePolicy,
}

#[cfg(feature = "rclone")]
impl RcloneConfig {
    pub fn production(process_config: process::Config, policy: RclonePolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), RclonePolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: RclonePolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: RclonePolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: RclonePolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "rclone")]
impl Default for RcloneConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "trunk")]
#[derive(Clone, Debug)]
pub struct TrunkConfig {
    pub core: ProcessCoreMode,
    pub policy: TrunkPolicy,
}

#[cfg(feature = "trunk")]
impl TrunkConfig {
    pub fn production(process_config: process::Config, policy: TrunkPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), TrunkPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: TrunkPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: TrunkPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: TrunkPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "trunk")]
impl Default for TrunkConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "python")]
#[derive(Clone, Debug)]
pub struct PythonConfig {
    pub core: ProcessCoreMode,
    pub policy: PythonPolicy,
}

#[cfg(feature = "python")]
impl PythonConfig {
    pub fn production(process_config: process::Config, policy: PythonPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), PythonPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: PythonPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: PythonPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: PythonPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "python")]
impl Default for PythonConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "rustc")]
#[derive(Clone, Debug)]
pub struct RustcConfig {
    pub core: ProcessCoreMode,
    pub policy: RustcPolicy,
}

#[cfg(feature = "rustc")]
impl RustcConfig {
    pub fn production(process_config: process::Config, policy: RustcPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), RustcPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: RustcPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: RustcPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: RustcPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "rustc")]
impl Default for RustcConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "ip")]
#[derive(Clone, Debug)]
pub struct IpConfig {
    pub core: ProcessCoreMode,
    pub policy: IpPolicy,
}

#[cfg(feature = "ip")]
impl IpConfig {
    pub fn production(process_config: process::Config, policy: IpPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), IpPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: IpPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: IpPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: IpPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "ip")]
impl Default for IpConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "fifo")]
#[derive(Clone, Debug)]
pub struct FifoConfig {
    pub core: ProcessCoreMode,
    pub policy: FifoPolicy,
}

#[cfg(feature = "fifo")]
impl FifoConfig {
    pub fn production(process_config: process::Config, policy: FifoPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), FifoPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: FifoPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: FifoPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: FifoPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "fifo")]
impl Default for FifoConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "kill")]
#[derive(Clone, Debug)]
pub struct KillConfig {
    pub core: ProcessCoreMode,
    pub policy: KillPolicy,
}

#[cfg(feature = "kill")]
impl KillConfig {
    pub fn production(process_config: process::Config, policy: KillPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), KillPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: KillPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: KillPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: KillPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "kill")]
impl Default for KillConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "gh")]
#[derive(Clone, Debug)]
pub struct GhConfig {
    pub core: ProcessCoreMode,
    pub policy: GhPolicy,
}

#[cfg(feature = "gh")]
impl GhConfig {
    pub fn production(process_config: process::Config, policy: GhPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), GhPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: GhPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: GhPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: GhPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "gh")]
impl Default for GhConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "procps")]
#[derive(Clone, Debug)]
pub struct ProcpsConfig {
    pub core: ProcessCoreMode,
    pub policy: ProcpsPolicy,
}

#[cfg(feature = "procps")]
impl ProcpsConfig {
    pub fn production(process_config: process::Config, policy: ProcpsPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), ProcpsPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: ProcpsPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: ProcpsPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: ProcpsPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "procps")]
impl Default for ProcpsConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "ss")]
#[derive(Clone, Debug)]
pub struct SsConfig {
    pub core: ProcessCoreMode,
    pub policy: SsPolicy,
}

#[cfg(feature = "ss")]
impl SsConfig {
    pub fn production(process_config: process::Config, policy: SsPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), SsPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: SsPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: SsPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: SsPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "ss")]
impl Default for SsConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "gpg")]
#[derive(Clone, Debug)]
pub struct GpgConfig {
    pub core: ProcessCoreMode,
    pub policy: GpgPolicy,
}

#[cfg(feature = "gpg")]
impl GpgConfig {
    pub fn production(process_config: process::Config, policy: GpgPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), GpgPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: GpgPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: GpgPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: GpgPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "gpg")]
impl Default for GpgConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "apt")]
#[derive(Clone, Debug)]
pub struct AptConfig {
    pub core: ProcessCoreMode,
    pub policy: AptPolicy,
}

#[cfg(feature = "apt")]
impl AptConfig {
    pub fn production(process_config: process::Config, policy: AptPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), AptPolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: AptPolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: AptPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: AptPolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "apt")]
impl Default for AptConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

#[cfg(feature = "uname")]
#[derive(Clone, Debug)]
pub struct UnameConfig {
    pub core: ProcessCoreMode,
    pub policy: UnamePolicy,
}

#[cfg(feature = "uname")]
impl UnameConfig {
    pub fn production(process_config: process::Config, policy: UnamePolicy) -> Self {
        Self {
            core: ProcessCoreMode::Production(process_config),
            policy,
        }
    }

    pub fn production_default() -> Self {
        Self::production(process::Config::default(), UnamePolicy::default())
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: MemoryProcessClient, policy: UnamePolicy) -> Self {
        Self {
            core: ProcessCoreMode::Memory(double),
            policy,
        }
    }

    pub fn spy_production(
        process_config: process::Config,
        recorder: ProcessSpyRecorder,
        policy: UnamePolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_production(process_config, recorder),
            policy,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(
        double: MemoryProcessClient,
        recorder: ProcessSpyRecorder,
        policy: UnamePolicy,
    ) -> Self {
        Self {
            core: ProcessCoreMode::spy_memory(double, recorder),
            policy,
        }
    }
}

#[cfg(feature = "uname")]
impl Default for UnameConfig {
    fn default() -> Self {
        Self::production_default()
    }
}

/// Core selection for the `disk` client.
#[cfg(all(feature = "disk", any(test, feature = "test-doubles")))]
pub type DiskCoreMode = CoreMode<DiskConfig, MemoryDiskClient, DiskSpyRecorder>;

#[cfg(all(feature = "disk", not(any(test, feature = "test-doubles"))))]
pub type DiskCoreMode = CoreMode<DiskConfig, DiskMemoryPlaceholder, DiskSpyRecorder>;

/// Core selection for the `node` client.
#[cfg(all(feature = "node", any(test, feature = "test-doubles")))]
pub type NodeCoreMode = CoreMode<NodeConfig, MemoryNodeClient, NodeSpyRecorder>;

#[cfg(all(feature = "node", not(any(test, feature = "test-doubles"))))]
pub type NodeCoreMode = CoreMode<NodeConfig, NodeMemoryPlaceholder, NodeSpyRecorder>;

/// Boot-time configuration selecting which `forge-clients` capabilities are enabled
/// and which core (`Production`, `Memory`, or `Spy`) backs each enabled client.
#[derive(Clone, Debug, Default)]
pub struct FacadeConfig {
    #[cfg(feature = "process")]
    pub process: Option<ProcessCoreMode>,
    #[cfg(feature = "git")]
    pub git: Option<GitConfig>,
    #[cfg(feature = "cargo")]
    pub cargo: Option<CargoConfig>,
    #[cfg(feature = "make")]
    pub make: Option<MakeConfig>,
    #[cfg(feature = "nodejs")]
    pub nodejs: Option<NodeJsConfig>,
    #[cfg(feature = "pg")]
    pub pg: Option<PgConfig>,
    #[cfg(feature = "systemd")]
    pub systemd: Option<SystemdConfig>,
    #[cfg(feature = "ssh")]
    pub ssh: Option<SshConfig>,
    #[cfg(feature = "rclone")]
    pub rclone: Option<RcloneConfig>,
    #[cfg(feature = "trunk")]
    pub trunk: Option<TrunkConfig>,
    #[cfg(feature = "python")]
    pub python: Option<PythonConfig>,
    #[cfg(feature = "rustc")]
    pub rustc: Option<RustcConfig>,
    #[cfg(feature = "ip")]
    pub ip: Option<IpConfig>,
    #[cfg(feature = "fifo")]
    pub fifo: Option<FifoConfig>,
    #[cfg(feature = "kill")]
    pub kill: Option<KillConfig>,
    #[cfg(feature = "gh")]
    pub gh: Option<GhConfig>,
    #[cfg(feature = "procps")]
    pub procps: Option<ProcpsConfig>,
    #[cfg(feature = "ss")]
    pub ss: Option<SsConfig>,
    #[cfg(feature = "gpg")]
    pub gpg: Option<GpgConfig>,
    #[cfg(feature = "apt")]
    pub apt: Option<AptConfig>,
    #[cfg(feature = "uname")]
    pub uname: Option<UnameConfig>,
    #[cfg(feature = "disk")]
    pub disk: Option<DiskCoreMode>,
    #[cfg(feature = "node")]
    pub node: Option<NodeCoreMode>,
}

impl FacadeConfig {
    pub fn empty() -> Self {
        Self::default()
    }

    #[cfg(feature = "process")]
    pub fn with_process(mut self, mode: ProcessCoreMode) -> Self {
        self.process = Some(mode);
        self
    }

    #[cfg(feature = "git")]
    pub fn with_git(mut self, config: GitConfig) -> Self {
        self.git = Some(config);
        self
    }

    #[cfg(feature = "cargo")]
    pub fn with_cargo(mut self, config: CargoConfig) -> Self {
        self.cargo = Some(config);
        self
    }

    #[cfg(feature = "make")]
    pub fn with_make(mut self, config: MakeConfig) -> Self {
        self.make = Some(config);
        self
    }

    #[cfg(feature = "nodejs")]
    pub fn with_nodejs(mut self, config: NodeJsConfig) -> Self {
        self.nodejs = Some(config);
        self
    }

    #[cfg(feature = "pg")]
    pub fn with_pg(mut self, config: PgConfig) -> Self {
        self.pg = Some(config);
        self
    }

    #[cfg(feature = "systemd")]
    pub fn with_systemd(mut self, config: SystemdConfig) -> Self {
        self.systemd = Some(config);
        self
    }

    #[cfg(feature = "ssh")]
    pub fn with_ssh(mut self, config: SshConfig) -> Self {
        self.ssh = Some(config);
        self
    }

    #[cfg(feature = "rclone")]
    pub fn with_rclone(mut self, config: RcloneConfig) -> Self {
        self.rclone = Some(config);
        self
    }

    #[cfg(feature = "trunk")]
    pub fn with_trunk(mut self, config: TrunkConfig) -> Self {
        self.trunk = Some(config);
        self
    }

    #[cfg(feature = "python")]
    pub fn with_python(mut self, config: PythonConfig) -> Self {
        self.python = Some(config);
        self
    }

    #[cfg(feature = "rustc")]
    pub fn with_rustc(mut self, config: RustcConfig) -> Self {
        self.rustc = Some(config);
        self
    }

    #[cfg(feature = "ip")]
    pub fn with_ip(mut self, config: IpConfig) -> Self {
        self.ip = Some(config);
        self
    }

    #[cfg(feature = "fifo")]
    pub fn with_fifo(mut self, config: FifoConfig) -> Self {
        self.fifo = Some(config);
        self
    }

    #[cfg(feature = "kill")]
    pub fn with_kill(mut self, config: KillConfig) -> Self {
        self.kill = Some(config);
        self
    }

    #[cfg(feature = "gh")]
    pub fn with_gh(mut self, config: GhConfig) -> Self {
        self.gh = Some(config);
        self
    }

    #[cfg(feature = "procps")]
    pub fn with_procps(mut self, config: ProcpsConfig) -> Self {
        self.procps = Some(config);
        self
    }

    #[cfg(feature = "ss")]
    pub fn with_ss(mut self, config: SsConfig) -> Self {
        self.ss = Some(config);
        self
    }

    #[cfg(feature = "gpg")]
    pub fn with_gpg(mut self, config: GpgConfig) -> Self {
        self.gpg = Some(config);
        self
    }

    #[cfg(feature = "apt")]
    pub fn with_apt(mut self, config: AptConfig) -> Self {
        self.apt = Some(config);
        self
    }

    #[cfg(feature = "uname")]
    pub fn with_uname(mut self, config: UnameConfig) -> Self {
        self.uname = Some(config);
        self
    }

    #[cfg(feature = "disk")]
    pub fn with_disk(mut self, mode: DiskCoreMode) -> Self {
        self.disk = Some(mode);
        self
    }

    #[cfg(feature = "node")]
    pub fn with_node(mut self, mode: NodeCoreMode) -> Self {
        self.node = Some(mode);
        self
    }

    /// Pure freeze-time validation across all enabled clients. Performs zero I/O.
    pub fn validate(&self) -> Result<(), FacadeError> {
        #[cfg(feature = "process")]
        if let Some(mode) = &self.process {
            validate_process_mode("process", mode)?;
        }

        #[cfg(feature = "git")]
        if let Some(git) = &self.git {
            validate_git_config(git)?;
        }

        #[cfg(feature = "cargo")]
        if let Some(cargo) = &self.cargo {
            validate_tool_config("cargo.process", &cargo.core, |cfg| {
                cargo.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "make")]
        if let Some(make) = &self.make {
            validate_tool_config("make.process", &make.core, |cfg| make.policy.validate(cfg))?;
        }

        #[cfg(feature = "nodejs")]
        if let Some(nodejs) = &self.nodejs {
            validate_tool_config("nodejs.process", &nodejs.core, |cfg| {
                nodejs.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "pg")]
        if let Some(pg) = &self.pg {
            validate_tool_config("pg.process", &pg.core, |cfg| pg.policy.validate(cfg))?;
        }

        #[cfg(feature = "systemd")]
        if let Some(systemd) = &self.systemd {
            validate_tool_config("systemd.process", &systemd.core, |cfg| {
                systemd.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "ssh")]
        if let Some(ssh) = &self.ssh {
            validate_tool_config("ssh.process", &ssh.core, |cfg| ssh.policy.validate(cfg))?;
        }

        #[cfg(feature = "rclone")]
        if let Some(rclone) = &self.rclone {
            validate_tool_config("rclone.process", &rclone.core, |cfg| {
                rclone.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "trunk")]
        if let Some(trunk) = &self.trunk {
            validate_tool_config("trunk.process", &trunk.core, |cfg| {
                trunk.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "python")]
        if let Some(python) = &self.python {
            validate_tool_config("python.process", &python.core, |cfg| {
                python.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "rustc")]
        if let Some(rustc) = &self.rustc {
            validate_tool_config("rustc.process", &rustc.core, |cfg| {
                rustc.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "ip")]
        if let Some(ip) = &self.ip {
            validate_tool_config("ip.process", &ip.core, |cfg| ip.policy.validate(cfg))?;
        }

        #[cfg(feature = "fifo")]
        if let Some(fifo) = &self.fifo {
            validate_tool_config("fifo.process", &fifo.core, |cfg| fifo.policy.validate(cfg))?;
        }

        #[cfg(feature = "kill")]
        if let Some(kill) = &self.kill {
            validate_tool_config("kill.process", &kill.core, |cfg| kill.policy.validate(cfg))?;
        }

        #[cfg(feature = "gh")]
        if let Some(gh) = &self.gh {
            validate_tool_config("gh.process", &gh.core, |cfg| gh.policy.validate(cfg))?;
        }

        #[cfg(feature = "procps")]
        if let Some(procps) = &self.procps {
            validate_tool_config("procps.process", &procps.core, |cfg| {
                procps.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "ss")]
        if let Some(ss) = &self.ss {
            validate_tool_config("ss.process", &ss.core, |cfg| ss.policy.validate(cfg))?;
        }

        #[cfg(feature = "gpg")]
        if let Some(gpg) = &self.gpg {
            validate_tool_config("gpg.process", &gpg.core, |cfg| gpg.policy.validate(cfg))?;
        }

        #[cfg(feature = "apt")]
        if let Some(apt) = &self.apt {
            validate_tool_config("apt.process", &apt.core, |cfg| apt.policy.validate(cfg))?;
        }

        #[cfg(feature = "uname")]
        if let Some(uname) = &self.uname {
            validate_tool_config("uname.process", &uname.core, |cfg| {
                uname.policy.validate(cfg)
            })?;
        }

        #[cfg(feature = "disk")]
        if let Some(mode) = &self.disk {
            validate_disk_mode(mode)?;
        }

        #[cfg(feature = "node")]
        if let Some(mode) = &self.node {
            validate_node_mode(mode)?;
        }

        Ok(())
    }
}

#[cfg(feature = "process")]
fn extract_process_config(mode: &ProcessCoreMode) -> &process::Config {
    match mode {
        CoreMode::Production(cfg)
        | CoreMode::Spy {
            inner: SpyInner::Production(cfg),
            ..
        } => cfg,
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem)
        | CoreMode::Spy {
            inner: SpyInner::Memory(mem),
            ..
        } => mem.config(),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

#[cfg(feature = "process")]
fn validate_process_mode(client_name: &str, mode: &ProcessCoreMode) -> Result<(), FacadeError> {
    extract_process_config(mode)
        .validate()
        .map_err(|err| FacadeError::Configuration(format!("{client_name} config invalid: {err}")))
}

#[cfg(any(
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "pg",
    feature = "systemd",
    feature = "ssh",
    feature = "rclone",
    feature = "trunk",
    feature = "python",
    feature = "rustc",
    feature = "ip",
    feature = "fifo",
    feature = "kill",
    feature = "gh",
    feature = "procps",
    feature = "ss",
    feature = "gpg",
    feature = "apt",
    feature = "uname"
))]
fn validate_tool_config(
    prefix: &str,
    core: &ProcessCoreMode,
    validate_policy: impl FnOnce(&process::Config) -> Result<(), String>,
) -> Result<(), FacadeError> {
    validate_process_mode(prefix, core)?;
    let proc_cfg = extract_process_config(core);
    validate_policy(proc_cfg).map_err(FacadeError::Configuration)
}

#[cfg(feature = "git")]
fn validate_git_config(git: &GitConfig) -> Result<(), FacadeError> {
    validate_process_mode("git.process", &git.core)?;
    let proc_cfg = extract_process_config(&git.core);
    let policy = &git.policy;

    if policy.program.trim().is_empty() {
        return Err(FacadeError::Configuration(
            "git.policy.program must not be empty or whitespace".into(),
        ));
    }
    if policy.timeout.is_zero() {
        return Err(FacadeError::Configuration(
            "git.policy.timeout must be greater than zero".into(),
        ));
    }
    if let Some(max_timeout) = proc_cfg.max_timeout {
        if policy.timeout > max_timeout {
            return Err(FacadeError::Configuration(format!(
                "git.policy.timeout ({:?}) exceeds process max_timeout ({max_timeout:?})",
                policy.timeout
            )));
        }
    }
    if policy.max_stdout == Some(0) {
        return Err(FacadeError::Configuration(
            "git.policy.max_stdout must not be Some(0)".into(),
        ));
    }
    if policy.max_stderr == Some(0) {
        return Err(FacadeError::Configuration(
            "git.policy.max_stderr must not be Some(0)".into(),
        ));
    }
    if let Some(cap) = proc_cfg.max_capture_bytes {
        if policy.max_stdout.is_some_and(|n| n > cap) {
            return Err(FacadeError::Configuration(format!(
                "git.policy.max_stdout exceeds process max_capture_bytes ({cap})"
            )));
        }
        if policy.max_stderr.is_some_and(|n| n > cap) {
            return Err(FacadeError::Configuration(format!(
                "git.policy.max_stderr exceeds process max_capture_bytes ({cap})"
            )));
        }
    }
    if let TeardownPolicy::ProcessGroup { grace, kill_wait } = policy.teardown {
        if grace.is_zero() && kill_wait.is_zero() {
            return Err(FacadeError::Configuration(
                "git.policy.teardown ProcessGroup requires non-zero grace or kill_wait".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "disk")]
fn validate_disk_mode(mode: &DiskCoreMode) -> Result<(), FacadeError> {
    match mode {
        CoreMode::Production(cfg)
        | CoreMode::Spy {
            inner: SpyInner::Production(cfg),
            ..
        } => cfg
            .validate()
            .map_err(|err| FacadeError::Configuration(format!("disk config invalid: {err}"))),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(_)
        | CoreMode::Spy {
            inner: SpyInner::Memory(_),
            ..
        } => Ok(()),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

#[cfg(feature = "node")]
fn validate_node_mode(mode: &NodeCoreMode) -> Result<(), FacadeError> {
    match mode {
        CoreMode::Production(cfg)
        | CoreMode::Spy {
            inner: SpyInner::Production(cfg),
            ..
        } => cfg
            .validate()
            .map_err(|err| FacadeError::Configuration(format!("node config invalid: {err}"))),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(_)
        | CoreMode::Spy {
            inner: SpyInner::Memory(_),
            ..
        } => Ok(()),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

/// Typed failure from facade configuration, registration, factory construction, or disabled access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FacadeError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
    DisabledClient {
        client: &'static str,
        binding: &'static str,
    },
}

impl fmt::Display for FacadeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "forge-clients configuration error: {msg}"),
            Self::Registration(err) => write!(f, "forge-clients registration error: {err}"),
            Self::Construction(msg) => write!(f, "forge-clients construction error: {msg}"),
            Self::DisabledClient { client, binding } => write!(
                f,
                "forge-clients client {client:?} is disabled in FacadeConfig (missing binding {binding:?})"
            ),
        }
    }
}

impl Error for FacadeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) | Self::DisabledClient { .. } => None,
        }
    }
}
