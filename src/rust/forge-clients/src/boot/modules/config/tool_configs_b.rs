#[cfg(any(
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
    feature = "uname",
))]
use super::ProcessCoreMode;
#[cfg(feature = "apt")]
use crate::apt::AptPolicy;
#[cfg(feature = "fifo")]
use crate::fifo::FifoPolicy;
#[cfg(feature = "gh")]
use crate::gh::GhPolicy;
#[cfg(feature = "gpg")]
use crate::gpg::GpgPolicy;
#[cfg(feature = "ip")]
use crate::ip::IpPolicy;
#[cfg(feature = "kill")]
use crate::kill::KillPolicy;
#[cfg(all(
    any(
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
        feature = "uname",
    ),
    any(test, feature = "test-doubles"),
))]
use crate::process::boot::memory::MemoryProcessClient;
#[cfg(any(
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
    feature = "uname",
))]
use crate::process::{self, ProcessSpyRecorder};
#[cfg(feature = "procps")]
use crate::procps::ProcpsPolicy;
#[cfg(feature = "python")]
use crate::python::PythonPolicy;
#[cfg(feature = "rustc")]
use crate::rustc::RustcPolicy;
#[cfg(feature = "ss")]
use crate::ss::SsPolicy;
#[cfg(feature = "uname")]
use crate::uname::UnamePolicy;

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
