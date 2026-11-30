use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

#[cfg(feature = "process")]
use crate::process;
#[cfg(feature = "git")]
use crate::process::TeardownPolicy;

#[cfg(all(feature = "disk", any(test, feature = "test-doubles")))]
use crate::disk::MemoryDiskClient;
#[cfg(feature = "disk")]
use crate::disk::{DiskConfig, DiskSpyRecorder};

#[cfg(all(feature = "node", any(test, feature = "test-doubles")))]
use crate::node::MemoryNodeClient;
#[cfg(feature = "node")]
use crate::node::{NodeConfig, NodeSpyRecorder};

#[cfg(all(feature = "disk", not(any(test, feature = "test-doubles"))))]
type DiskMemoryPlaceholder = std::convert::Infallible;
#[cfg(all(feature = "node", not(any(test, feature = "test-doubles"))))]
type NodeMemoryPlaceholder = std::convert::Infallible;

#[cfg(feature = "cargo")]
use super::tool_configs_a::CargoConfig;
#[cfg(feature = "git")]
use super::tool_configs_a::GitConfig;
#[cfg(feature = "make")]
use super::tool_configs_a::MakeConfig;
#[cfg(feature = "nodejs")]
use super::tool_configs_a::NodeJsConfig;
#[cfg(feature = "pg")]
use super::tool_configs_a::PgConfig;
#[cfg(feature = "rclone")]
use super::tool_configs_a::RcloneConfig;
#[cfg(feature = "ssh")]
use super::tool_configs_a::SshConfig;
#[cfg(feature = "systemd")]
use super::tool_configs_a::SystemdConfig;
#[cfg(feature = "trunk")]
use super::tool_configs_a::TrunkConfig;
#[cfg(feature = "apt")]
use super::tool_configs_b::AptConfig;
#[cfg(feature = "fifo")]
use super::tool_configs_b::FifoConfig;
#[cfg(feature = "gh")]
use super::tool_configs_b::GhConfig;
#[cfg(feature = "gpg")]
use super::tool_configs_b::GpgConfig;
#[cfg(feature = "ip")]
use super::tool_configs_b::IpConfig;
#[cfg(feature = "kill")]
use super::tool_configs_b::KillConfig;
#[cfg(feature = "procps")]
use super::tool_configs_b::ProcpsConfig;
#[cfg(feature = "python")]
use super::tool_configs_b::PythonConfig;
#[cfg(feature = "rustc")]
use super::tool_configs_b::RustcConfig;
#[cfg(feature = "ss")]
use super::tool_configs_b::SsConfig;
#[cfg(feature = "uname")]
use super::tool_configs_b::UnameConfig;
#[cfg(feature = "process")]
use super::ProcessCoreMode;
#[cfg(any(feature = "process", feature = "disk", feature = "node"))]
use super::{CoreMode, SpyInner};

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
