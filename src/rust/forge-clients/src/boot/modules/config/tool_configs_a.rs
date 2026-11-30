#[cfg(any(
    feature = "git",
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "pg",
    feature = "systemd",
    feature = "ssh",
    feature = "rclone",
    feature = "trunk",
))]
use super::ProcessCoreMode;
#[cfg(feature = "cargo")]
use crate::cargo::CargoPolicy;
#[cfg(feature = "git")]
use crate::git::GitPolicy;
#[cfg(feature = "make")]
use crate::make::MakePolicy;
#[cfg(feature = "nodejs")]
use crate::nodejs::NodeJsPolicy;
#[cfg(feature = "pg")]
use crate::pg::PgPolicy;
#[cfg(all(
    any(
        feature = "git",
        feature = "cargo",
        feature = "make",
        feature = "nodejs",
        feature = "pg",
        feature = "systemd",
        feature = "ssh",
        feature = "rclone",
        feature = "trunk",
    ),
    any(test, feature = "test-doubles"),
))]
use crate::process::boot::memory::MemoryProcessClient;
#[cfg(any(
    feature = "git",
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "pg",
    feature = "systemd",
    feature = "ssh",
    feature = "rclone",
    feature = "trunk",
))]
use crate::process::{self, ProcessSpyRecorder};
#[cfg(feature = "rclone")]
use crate::rclone::RclonePolicy;
#[cfg(feature = "ssh")]
use crate::ssh::SshPolicy;
#[cfg(feature = "systemd")]
use crate::systemd::SystemdPolicy;
#[cfg(feature = "trunk")]
use crate::trunk::TrunkPolicy;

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
