//! Runtime facade bundle ([`Clients`]), [`FacadeFactory`], [`FacadeProvider`],
//! and effect-free `register(config)` staged before `Registry::freeze()`.

#[cfg(any(feature = "process", feature = "disk", feature = "node"))]
use super::config::{CoreMode, SpyInner};
use super::config::{FacadeConfig, FacadeError};
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;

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
use crate::process::SharedProcessIo;
#[cfg(feature = "process")]
use crate::process::{
    spy_process, DynProcessIo, ProcessCall, ProcessOps, ProcessService, SystemProcessClient,
    PROCESS_BINDING,
};

#[cfg(feature = "git")]
use crate::git::{GitClient, GitOps, GitRepo, GIT_BINDING};
#[cfg(feature = "git")]
use std::path::Path;

#[cfg(feature = "apt")]
use crate::apt::{AptClient, AptOps, APT_BINDING};
#[cfg(feature = "cargo")]
use crate::cargo::{CargoClient, CargoOps, CARGO_BINDING};
#[cfg(feature = "fifo")]
use crate::fifo::{FifoClient, FifoOps, FIFO_BINDING};
#[cfg(feature = "gh")]
use crate::gh::{GhClient, GhOps, GH_BINDING};
#[cfg(feature = "gpg")]
use crate::gpg::{GpgClient, GpgOps, GPG_BINDING};
#[cfg(feature = "ip")]
use crate::ip::{IpClient, IpOps, IP_BINDING};
#[cfg(feature = "kill")]
use crate::kill::{KillClient, KillOps, KILL_BINDING};
#[cfg(feature = "make")]
use crate::make::{MakeClient, MakeOps, MAKE_BINDING};
#[cfg(feature = "nodejs")]
use crate::nodejs::{NodeJsClient, NodeJsOps, NODEJS_BINDING};
#[cfg(feature = "pg")]
use crate::pg::{PgClient, PgOps, PG_BINDING};
#[cfg(feature = "procps")]
use crate::procps::{ProcpsClient, ProcpsOps, PROCPS_BINDING};
#[cfg(feature = "python")]
use crate::python::{PythonClient, PythonOps, PYTHON_BINDING};
#[cfg(feature = "rclone")]
use crate::rclone::{RcloneClient, RcloneOps, RCLONE_BINDING};
#[cfg(feature = "rustc")]
use crate::rustc::{RustcClient, RustcOps, RUSTC_BINDING};
#[cfg(feature = "ss")]
use crate::ss::{SsClient, SsOps, SS_BINDING};
#[cfg(feature = "ssh")]
use crate::ssh::{SshClient, SshOps, SSH_BINDING};
#[cfg(feature = "systemd")]
use crate::systemd::{SystemdClient, SystemdOps, SYSTEMD_BINDING};
#[cfg(feature = "trunk")]
use crate::trunk::{TrunkClient, TrunkOps, TRUNK_BINDING};
#[cfg(feature = "uname")]
use crate::uname::{UnameClient, UnameOps, UNAME_BINDING};

#[cfg(feature = "disk")]
use crate::disk::{spy_disk, DiskClientFactory, DiskOps, DiskService, DISK_BINDING};

#[cfg(feature = "node")]
use crate::node::{spy_node, NodeClientFactory, NodeOps, NodeService, NODE_BINDING};

/// Registry group identity for `forge_clients::boot`.
pub const GROUP_ID: &str = "forge.clients";

/// Root binding always published when `forge_clients::boot::register` succeeds.
pub const FACADE_BINDING: &str = "forge.clients.facade";

/// Boot-assembled collection of enabled `forge-clients` trait facades.
#[derive(Default)]
pub struct Clients {
    #[cfg(feature = "process")]
    process: Option<Arc<dyn ProcessOps>>,
    #[cfg(feature = "git")]
    git: Option<Arc<dyn GitOps>>,
    #[cfg(feature = "cargo")]
    cargo: Option<Arc<dyn CargoOps>>,
    #[cfg(feature = "make")]
    make: Option<Arc<dyn MakeOps>>,
    #[cfg(feature = "nodejs")]
    nodejs: Option<Arc<dyn NodeJsOps>>,
    #[cfg(feature = "pg")]
    pg: Option<Arc<dyn PgOps>>,
    #[cfg(feature = "systemd")]
    systemd: Option<Arc<dyn SystemdOps>>,
    #[cfg(feature = "ssh")]
    ssh: Option<Arc<dyn SshOps>>,
    #[cfg(feature = "rclone")]
    rclone: Option<Arc<dyn RcloneOps>>,
    #[cfg(feature = "trunk")]
    trunk: Option<Arc<dyn TrunkOps>>,
    #[cfg(feature = "python")]
    python: Option<Arc<dyn PythonOps>>,
    #[cfg(feature = "rustc")]
    rustc: Option<Arc<dyn RustcOps>>,
    #[cfg(feature = "ip")]
    ip: Option<Arc<dyn IpOps>>,
    #[cfg(feature = "fifo")]
    fifo: Option<Arc<dyn FifoOps>>,
    #[cfg(feature = "kill")]
    kill: Option<Arc<dyn KillOps>>,
    #[cfg(feature = "gh")]
    gh: Option<Arc<dyn GhOps>>,
    #[cfg(feature = "procps")]
    procps: Option<Arc<dyn ProcpsOps>>,
    #[cfg(feature = "ss")]
    ss: Option<Arc<dyn SsOps>>,
    #[cfg(feature = "gpg")]
    gpg: Option<Arc<dyn GpgOps>>,
    #[cfg(feature = "apt")]
    apt: Option<Arc<dyn AptOps>>,
    #[cfg(feature = "uname")]
    uname: Option<Arc<dyn UnameOps>>,
    #[cfg(feature = "disk")]
    disk: Option<Arc<dyn DiskOps>>,
    #[cfg(feature = "node")]
    node: Option<Arc<dyn NodeOps>>,
}

impl fmt::Debug for Clients {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Clients");
        #[cfg(feature = "process")]
        s.field("process", &self.process.is_some());
        #[cfg(feature = "git")]
        s.field("git", &self.git.is_some());
        #[cfg(feature = "cargo")]
        s.field("cargo", &self.cargo.is_some());
        #[cfg(feature = "make")]
        s.field("make", &self.make.is_some());
        #[cfg(feature = "nodejs")]
        s.field("nodejs", &self.nodejs.is_some());
        #[cfg(feature = "pg")]
        s.field("pg", &self.pg.is_some());
        #[cfg(feature = "systemd")]
        s.field("systemd", &self.systemd.is_some());
        #[cfg(feature = "ssh")]
        s.field("ssh", &self.ssh.is_some());
        #[cfg(feature = "rclone")]
        s.field("rclone", &self.rclone.is_some());
        #[cfg(feature = "trunk")]
        s.field("trunk", &self.trunk.is_some());
        #[cfg(feature = "python")]
        s.field("python", &self.python.is_some());
        #[cfg(feature = "rustc")]
        s.field("rustc", &self.rustc.is_some());
        #[cfg(feature = "ip")]
        s.field("ip", &self.ip.is_some());
        #[cfg(feature = "fifo")]
        s.field("fifo", &self.fifo.is_some());
        #[cfg(feature = "kill")]
        s.field("kill", &self.kill.is_some());
        #[cfg(feature = "gh")]
        s.field("gh", &self.gh.is_some());
        #[cfg(feature = "procps")]
        s.field("procps", &self.procps.is_some());
        #[cfg(feature = "ss")]
        s.field("ss", &self.ss.is_some());
        #[cfg(feature = "gpg")]
        s.field("gpg", &self.gpg.is_some());
        #[cfg(feature = "apt")]
        s.field("apt", &self.apt.is_some());
        #[cfg(feature = "uname")]
        s.field("uname", &self.uname.is_some());
        #[cfg(feature = "disk")]
        s.field("disk", &self.disk.is_some());
        #[cfg(feature = "node")]
        s.field("node", &self.node.is_some());
        s.finish()
    }
}

impl Clients {
    /// Borrow the enabled `process` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "process")]
    pub fn process(&self) -> Result<&dyn ProcessOps, FacadeError> {
        self.process.as_deref().ok_or(FacadeError::DisabledClient {
            client: "process",
            binding: PROCESS_BINDING,
        })
    }

    /// Borrow the enabled `git` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "git")]
    pub fn git(&self) -> Result<&dyn GitOps, FacadeError> {
        self.git.as_deref().ok_or(FacadeError::DisabledClient {
            client: "git",
            binding: GIT_BINDING,
        })
    }

    /// Borrow the enabled `cargo` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "cargo")]
    pub fn cargo(&self) -> Result<&dyn CargoOps, FacadeError> {
        self.cargo.as_deref().ok_or(FacadeError::DisabledClient {
            client: "cargo",
            binding: CARGO_BINDING,
        })
    }

    /// Borrow the enabled `make` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "make")]
    pub fn make(&self) -> Result<&dyn MakeOps, FacadeError> {
        self.make.as_deref().ok_or(FacadeError::DisabledClient {
            client: "make",
            binding: MAKE_BINDING,
        })
    }

    /// Borrow the enabled `nodejs` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "nodejs")]
    pub fn nodejs(&self) -> Result<&dyn NodeJsOps, FacadeError> {
        self.nodejs.as_deref().ok_or(FacadeError::DisabledClient {
            client: "nodejs",
            binding: NODEJS_BINDING,
        })
    }

    /// Borrow the enabled `pg` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "pg")]
    pub fn pg(&self) -> Result<&dyn PgOps, FacadeError> {
        self.pg.as_deref().ok_or(FacadeError::DisabledClient {
            client: "pg",
            binding: PG_BINDING,
        })
    }

    /// Borrow the enabled `systemd` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "systemd")]
    pub fn systemd(&self) -> Result<&dyn SystemdOps, FacadeError> {
        self.systemd.as_deref().ok_or(FacadeError::DisabledClient {
            client: "systemd",
            binding: SYSTEMD_BINDING,
        })
    }

    /// Borrow the enabled `ssh` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "ssh")]
    pub fn ssh(&self) -> Result<&dyn SshOps, FacadeError> {
        self.ssh.as_deref().ok_or(FacadeError::DisabledClient {
            client: "ssh",
            binding: SSH_BINDING,
        })
    }

    /// Borrow the enabled `rclone` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "rclone")]
    pub fn rclone(&self) -> Result<&dyn RcloneOps, FacadeError> {
        self.rclone.as_deref().ok_or(FacadeError::DisabledClient {
            client: "rclone",
            binding: RCLONE_BINDING,
        })
    }

    /// Borrow the enabled `trunk` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "trunk")]
    pub fn trunk(&self) -> Result<&dyn TrunkOps, FacadeError> {
        self.trunk.as_deref().ok_or(FacadeError::DisabledClient {
            client: "trunk",
            binding: TRUNK_BINDING,
        })
    }

    /// Borrow the enabled `python` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "python")]
    pub fn python(&self) -> Result<&dyn PythonOps, FacadeError> {
        self.python.as_deref().ok_or(FacadeError::DisabledClient {
            client: "python",
            binding: PYTHON_BINDING,
        })
    }

    /// Borrow the enabled `rustc` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "rustc")]
    pub fn rustc(&self) -> Result<&dyn RustcOps, FacadeError> {
        self.rustc.as_deref().ok_or(FacadeError::DisabledClient {
            client: "rustc",
            binding: RUSTC_BINDING,
        })
    }

    /// Borrow the enabled `ip` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "ip")]
    pub fn ip(&self) -> Result<&dyn IpOps, FacadeError> {
        self.ip.as_deref().ok_or(FacadeError::DisabledClient {
            client: "ip",
            binding: IP_BINDING,
        })
    }

    /// Borrow the enabled `fifo` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "fifo")]
    pub fn fifo(&self) -> Result<&dyn FifoOps, FacadeError> {
        self.fifo.as_deref().ok_or(FacadeError::DisabledClient {
            client: "fifo",
            binding: FIFO_BINDING,
        })
    }

    /// Borrow the enabled `kill` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "kill")]
    pub fn kill(&self) -> Result<&dyn KillOps, FacadeError> {
        self.kill.as_deref().ok_or(FacadeError::DisabledClient {
            client: "kill",
            binding: KILL_BINDING,
        })
    }

    /// Borrow the enabled `gh` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "gh")]
    pub fn gh(&self) -> Result<&dyn GhOps, FacadeError> {
        self.gh.as_deref().ok_or(FacadeError::DisabledClient {
            client: "gh",
            binding: GH_BINDING,
        })
    }

    /// Borrow the enabled `procps` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "procps")]
    pub fn procps(&self) -> Result<&dyn ProcpsOps, FacadeError> {
        self.procps.as_deref().ok_or(FacadeError::DisabledClient {
            client: "procps",
            binding: PROCPS_BINDING,
        })
    }

    /// Borrow the enabled `ss` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "ss")]
    pub fn ss(&self) -> Result<&dyn SsOps, FacadeError> {
        self.ss.as_deref().ok_or(FacadeError::DisabledClient {
            client: "ss",
            binding: SS_BINDING,
        })
    }

    /// Borrow the enabled `gpg` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "gpg")]
    pub fn gpg(&self) -> Result<&dyn GpgOps, FacadeError> {
        self.gpg.as_deref().ok_or(FacadeError::DisabledClient {
            client: "gpg",
            binding: GPG_BINDING,
        })
    }

    /// Borrow the enabled `apt` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "apt")]
    pub fn apt(&self) -> Result<&dyn AptOps, FacadeError> {
        self.apt.as_deref().ok_or(FacadeError::DisabledClient {
            client: "apt",
            binding: APT_BINDING,
        })
    }

    /// Borrow the enabled `uname` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "uname")]
    pub fn uname(&self) -> Result<&dyn UnameOps, FacadeError> {
        self.uname.as_deref().ok_or(FacadeError::DisabledClient {
            client: "uname",
            binding: UNAME_BINDING,
        })
    }

    /// Borrow the enabled `disk` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "disk")]
    pub fn disk(&self) -> Result<&dyn DiskOps, FacadeError> {
        self.disk.as_deref().ok_or(FacadeError::DisabledClient {
            client: "disk",
            binding: DISK_BINDING,
        })
    }

    /// Borrow the enabled `node` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "node")]
    pub fn node(&self) -> Result<&dyn NodeOps, FacadeError> {
        self.node.as_deref().ok_or(FacadeError::DisabledClient {
            client: "node",
            binding: NODE_BINDING,
        })
    }
}

/// Repeatable `Factory` staged by [`register`] that constructs the configured
/// [`FacadeProvider`] after `Registry::freeze()`.
#[derive(Clone, Debug)]
pub struct FacadeFactory {
    config: FacadeConfig,
}

impl FacadeFactory {
    pub(crate) fn new(config: FacadeConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &FacadeConfig {
        &self.config
    }
}

impl Factory<FacadeProvider> for FacadeFactory {
    type Error = FacadeError;

    fn create(&self) -> Result<FacadeProvider, Self::Error> {
        self.config.validate()?;

        #[cfg_attr(
            not(any(
                feature = "process",
                feature = "git",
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
                feature = "uname",
                feature = "disk",
                feature = "node"
            )),
            allow(unused_mut)
        )]
        let mut clients = Clients::default();

        #[cfg(feature = "process")]
        if let Some(mode) = &self.config.process {
            let io = build_process_io(mode);
            clients.process = Some(Arc::new(ProcessService::new(io)));
        }

        #[cfg(feature = "git")]
        if let Some(git_cfg) = &self.config.git {
            let io = build_process_io(&git_cfg.core);
            let git = GitClient::new(SharedProcessIo::new(io), git_cfg.policy.clone());
            clients.git = Some(Arc::new(git));
        }

        #[cfg(feature = "cargo")]
        if let Some(cfg) = &self.config.cargo {
            let io = build_process_io(&cfg.core);
            clients.cargo = Some(Arc::new(CargoClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "make")]
        if let Some(cfg) = &self.config.make {
            let io = build_process_io(&cfg.core);
            clients.make = Some(Arc::new(MakeClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "nodejs")]
        if let Some(cfg) = &self.config.nodejs {
            let io = build_process_io(&cfg.core);
            clients.nodejs = Some(Arc::new(NodeJsClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "pg")]
        if let Some(cfg) = &self.config.pg {
            let io = build_process_io(&cfg.core);
            clients.pg = Some(Arc::new(PgClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "systemd")]
        if let Some(cfg) = &self.config.systemd {
            let io = build_process_io(&cfg.core);
            clients.systemd = Some(Arc::new(SystemdClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "ssh")]
        if let Some(cfg) = &self.config.ssh {
            let io = build_process_io(&cfg.core);
            clients.ssh = Some(Arc::new(SshClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "rclone")]
        if let Some(cfg) = &self.config.rclone {
            let io = build_process_io(&cfg.core);
            clients.rclone = Some(Arc::new(RcloneClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "trunk")]
        if let Some(cfg) = &self.config.trunk {
            let io = build_process_io(&cfg.core);
            clients.trunk = Some(Arc::new(TrunkClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "python")]
        if let Some(cfg) = &self.config.python {
            let io = build_process_io(&cfg.core);
            clients.python = Some(Arc::new(PythonClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "rustc")]
        if let Some(cfg) = &self.config.rustc {
            let io = build_process_io(&cfg.core);
            clients.rustc = Some(Arc::new(RustcClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "ip")]
        if let Some(cfg) = &self.config.ip {
            let io = build_process_io(&cfg.core);
            clients.ip = Some(Arc::new(IpClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "fifo")]
        if let Some(cfg) = &self.config.fifo {
            let io = build_process_io(&cfg.core);
            clients.fifo = Some(Arc::new(FifoClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "kill")]
        if let Some(cfg) = &self.config.kill {
            let io = build_process_io(&cfg.core);
            clients.kill = Some(Arc::new(KillClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "gh")]
        if let Some(cfg) = &self.config.gh {
            let io = build_process_io(&cfg.core);
            clients.gh = Some(Arc::new(GhClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "procps")]
        if let Some(cfg) = &self.config.procps {
            let io = build_process_io(&cfg.core);
            clients.procps = Some(Arc::new(ProcpsClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "ss")]
        if let Some(cfg) = &self.config.ss {
            let io = build_process_io(&cfg.core);
            clients.ss = Some(Arc::new(SsClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "gpg")]
        if let Some(cfg) = &self.config.gpg {
            let io = build_process_io(&cfg.core);
            clients.gpg = Some(Arc::new(GpgClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "apt")]
        if let Some(cfg) = &self.config.apt {
            let io = build_process_io(&cfg.core);
            clients.apt = Some(Arc::new(AptClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "uname")]
        if let Some(cfg) = &self.config.uname {
            let io = build_process_io(&cfg.core);
            clients.uname = Some(Arc::new(UnameClient::new(
                SharedProcessIo::new(io),
                cfg.policy.clone(),
            )));
        }

        #[cfg(feature = "disk")]
        if let Some(mode) = &self.config.disk {
            let io = build_disk_io(mode)?;
            clients.disk = Some(Arc::new(DiskService::new(io)));
        }

        #[cfg(feature = "node")]
        if let Some(mode) = &self.config.node {
            let io = build_node_io(mode)?;
            clients.node = Some(Arc::new(NodeService::new(io)));
        }

        Ok(FacadeProvider::new(Arc::new(clients)))
    }
}

/// Shareable singleton provider injected into services that declare client binding requirements.
pub struct FacadeProvider {
    inner: Singleton<Arc<Clients>>,
}

impl fmt::Debug for FacadeProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FacadeProvider")
            .field("clients", self.clients())
            .finish()
    }
}

impl Clone for FacadeProvider {
    fn clone(&self) -> Self {
        match self.inner.acquire() {
            Ok(clients) => Self::new(Arc::clone(clients)),
            Err(never) => match never {},
        }
    }
}

impl FacadeProvider {
    pub fn new(clients: Arc<Clients>) -> Self {
        Self {
            inner: Singleton::new(clients),
        }
    }

    pub fn clients(&self) -> &Clients {
        match self.inner.acquire() {
            Ok(clients) => clients,
            Err(never) => match never {},
        }
    }

    #[cfg(feature = "process")]
    pub fn process(&self) -> Result<&dyn ProcessOps, FacadeError> {
        self.clients().process()
    }

    #[cfg(feature = "process")]
    pub fn process_call(&self, program: impl Into<String>) -> Result<ProcessCall<'_>, FacadeError> {
        Ok(self.process()?.call(program))
    }

    #[cfg(feature = "git")]
    pub fn git(&self) -> Result<&dyn GitOps, FacadeError> {
        self.clients().git()
    }

    #[cfg(feature = "git")]
    pub fn git_repo<'a>(&'a self, repo: &'a Path) -> Result<GitRepo<'a>, FacadeError> {
        Ok(self.git()?.repo(repo))
    }

    #[cfg(feature = "cargo")]
    pub fn cargo(&self) -> Result<&dyn CargoOps, FacadeError> {
        self.clients().cargo()
    }

    #[cfg(feature = "make")]
    pub fn make(&self) -> Result<&dyn MakeOps, FacadeError> {
        self.clients().make()
    }

    #[cfg(feature = "nodejs")]
    pub fn nodejs(&self) -> Result<&dyn NodeJsOps, FacadeError> {
        self.clients().nodejs()
    }

    #[cfg(feature = "pg")]
    pub fn pg(&self) -> Result<&dyn PgOps, FacadeError> {
        self.clients().pg()
    }

    #[cfg(feature = "systemd")]
    pub fn systemd(&self) -> Result<&dyn SystemdOps, FacadeError> {
        self.clients().systemd()
    }

    #[cfg(feature = "ssh")]
    pub fn ssh(&self) -> Result<&dyn SshOps, FacadeError> {
        self.clients().ssh()
    }

    #[cfg(feature = "rclone")]
    pub fn rclone(&self) -> Result<&dyn RcloneOps, FacadeError> {
        self.clients().rclone()
    }

    #[cfg(feature = "trunk")]
    pub fn trunk(&self) -> Result<&dyn TrunkOps, FacadeError> {
        self.clients().trunk()
    }

    #[cfg(feature = "python")]
    pub fn python(&self) -> Result<&dyn PythonOps, FacadeError> {
        self.clients().python()
    }

    #[cfg(feature = "rustc")]
    pub fn rustc(&self) -> Result<&dyn RustcOps, FacadeError> {
        self.clients().rustc()
    }

    #[cfg(feature = "ip")]
    pub fn ip(&self) -> Result<&dyn IpOps, FacadeError> {
        self.clients().ip()
    }

    #[cfg(feature = "fifo")]
    pub fn fifo(&self) -> Result<&dyn FifoOps, FacadeError> {
        self.clients().fifo()
    }

    #[cfg(feature = "kill")]
    pub fn kill(&self) -> Result<&dyn KillOps, FacadeError> {
        self.clients().kill()
    }

    #[cfg(feature = "gh")]
    pub fn gh(&self) -> Result<&dyn GhOps, FacadeError> {
        self.clients().gh()
    }

    #[cfg(feature = "procps")]
    pub fn procps(&self) -> Result<&dyn ProcpsOps, FacadeError> {
        self.clients().procps()
    }

    #[cfg(feature = "ss")]
    pub fn ss(&self) -> Result<&dyn SsOps, FacadeError> {
        self.clients().ss()
    }

    #[cfg(feature = "gpg")]
    pub fn gpg(&self) -> Result<&dyn GpgOps, FacadeError> {
        self.clients().gpg()
    }

    #[cfg(feature = "apt")]
    pub fn apt(&self) -> Result<&dyn AptOps, FacadeError> {
        self.clients().apt()
    }

    #[cfg(feature = "uname")]
    pub fn uname(&self) -> Result<&dyn UnameOps, FacadeError> {
        self.clients().uname()
    }

    #[cfg(feature = "disk")]
    pub fn disk(&self) -> Result<&dyn DiskOps, FacadeError> {
        self.clients().disk()
    }

    #[cfg(feature = "node")]
    pub fn node(&self) -> Result<&dyn NodeOps, FacadeError> {
        self.clients().node()
    }
}

impl InstanceProvider<Arc<Clients>> for FacadeProvider {
    type Error = Infallible;
    type Lease<'a>
        = &'a Arc<Clients>
    where
        Self: 'a,
        Arc<Clients>: 'a;

    fn acquire<'a>(&'a self) -> Result<Self::Lease<'a>, Self::Error>
    where
        Arc<Clients>: 'a,
    {
        self.inner.acquire()
    }
}

/// Effect-free registrar validating `config` and dynamically publishing
/// [`FACADE_BINDING`] plus ONLY the bindings enabled in `config`.
pub fn register(config: FacadeConfig) -> Result<PreparedGroup<FacadeFactory>, FacadeError> {
    config.validate()?;

    #[cfg_attr(
        not(any(
            feature = "process",
            feature = "git",
            feature = "cargo",
            feature = "make",
            feature = "nodejs",
            feature = "pg",
            feature = "systemd",
            feature = "ssh",
            feature = "rclone",
            feature = "trunk",
            feature = "python",
            feature = "disk",
            feature = "node"
        )),
        allow(unused_mut)
    )]
    let mut provides = vec![FACADE_BINDING];
    #[cfg(feature = "process")]
    if config.process.is_some() {
        provides.push(PROCESS_BINDING);
    }
    #[cfg(feature = "git")]
    if config.git.is_some() {
        provides.push(GIT_BINDING);
    }
    #[cfg(feature = "cargo")]
    if config.cargo.is_some() {
        provides.push(CARGO_BINDING);
    }
    #[cfg(feature = "make")]
    if config.make.is_some() {
        provides.push(MAKE_BINDING);
    }
    #[cfg(feature = "nodejs")]
    if config.nodejs.is_some() {
        provides.push(NODEJS_BINDING);
    }
    #[cfg(feature = "pg")]
    if config.pg.is_some() {
        provides.push(PG_BINDING);
    }
    #[cfg(feature = "systemd")]
    if config.systemd.is_some() {
        provides.push(SYSTEMD_BINDING);
    }
    #[cfg(feature = "ssh")]
    if config.ssh.is_some() {
        provides.push(SSH_BINDING);
    }
    #[cfg(feature = "rclone")]
    if config.rclone.is_some() {
        provides.push(RCLONE_BINDING);
    }
    #[cfg(feature = "trunk")]
    if config.trunk.is_some() {
        provides.push(TRUNK_BINDING);
    }
    #[cfg(feature = "python")]
    if config.python.is_some() {
        provides.push(PYTHON_BINDING);
    }
    #[cfg(feature = "rustc")]
    if config.rustc.is_some() {
        provides.push(RUSTC_BINDING);
    }
    #[cfg(feature = "ip")]
    if config.ip.is_some() {
        provides.push(IP_BINDING);
    }
    #[cfg(feature = "fifo")]
    if config.fifo.is_some() {
        provides.push(FIFO_BINDING);
    }
    #[cfg(feature = "kill")]
    if config.kill.is_some() {
        provides.push(KILL_BINDING);
    }
    #[cfg(feature = "gh")]
    if config.gh.is_some() {
        provides.push(GH_BINDING);
    }
    #[cfg(feature = "procps")]
    if config.procps.is_some() {
        provides.push(PROCPS_BINDING);
    }
    #[cfg(feature = "ss")]
    if config.ss.is_some() {
        provides.push(SS_BINDING);
    }
    #[cfg(feature = "gpg")]
    if config.gpg.is_some() {
        provides.push(GPG_BINDING);
    }
    #[cfg(feature = "apt")]
    if config.apt.is_some() {
        provides.push(APT_BINDING);
    }
    #[cfg(feature = "uname")]
    if config.uname.is_some() {
        provides.push(UNAME_BINDING);
    }
    #[cfg(feature = "disk")]
    if config.disk.is_some() {
        provides.push(DISK_BINDING);
    }
    #[cfg(feature = "node")]
    if config.node.is_some() {
        provides.push(NODE_BINDING);
    }

    PreparedGroup::new(GROUP_ID, &provides, &[], FacadeFactory::new(config))
        .map_err(FacadeError::Registration)
}

#[cfg(feature = "process")]
fn build_process_io(mode: &super::config::ProcessCoreMode) -> Arc<DynProcessIo> {
    match mode {
        CoreMode::Production(cfg) => Arc::new(SystemProcessClient::new(cfg.clone())),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Arc::new(mem.clone()),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => Arc::new(spy_process(
                SystemProcessClient::new(cfg.clone()),
                recorder.clone(),
            )),
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Arc::new(spy_process(mem.clone(), recorder.clone())),
            #[cfg(not(any(test, feature = "test-doubles")))]
            SpyInner::_MemoryDisabled(never, _) => match *never {},
        },
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _) => match *never {},
    }
}

#[cfg(feature = "disk")]
fn build_disk_io(
    mode: &super::config::DiskCoreMode,
) -> Result<Arc<crate::disk::DynDiskIo>, FacadeError> {
    match mode {
        CoreMode::Production(cfg) => {
            let client = DiskClientFactory::from_config(cfg.clone())
                .map_err(|err| FacadeError::Configuration(err.to_string()))?
                .create()
                .map_err(|err| FacadeError::Construction(format!("disk init failed: {err}")))?;
            Ok(Arc::new(client))
        }
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Ok(Arc::new(mem.clone())),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => {
                let client = DiskClientFactory::from_config(cfg.clone())
                    .map_err(|err| FacadeError::Configuration(err.to_string()))?
                    .create()
                    .map_err(|err| FacadeError::Construction(format!("disk init failed: {err}")))?;
                Ok(Arc::new(spy_disk(client, recorder.clone())))
            }
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Ok(Arc::new(spy_disk(mem.clone(), recorder.clone()))),
            #[cfg(not(any(test, feature = "test-doubles")))]
            SpyInner::_MemoryDisabled(never, _) => match *never {},
        },
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _) => match *never {},
    }
}

#[cfg(feature = "node")]
fn build_node_io(
    mode: &super::config::NodeCoreMode,
) -> Result<Arc<crate::node::DynNodeIo>, FacadeError> {
    match mode {
        CoreMode::Production(cfg) => {
            let client = NodeClientFactory::from_config(cfg.clone())
                .map_err(|err| FacadeError::Configuration(err.to_string()))?
                .create()
                .map_err(|err| FacadeError::Construction(format!("node init failed: {err}")))?;
            Ok(Arc::new(client))
        }
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Ok(Arc::new(mem.clone())),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => {
                let client = NodeClientFactory::from_config(cfg.clone())
                    .map_err(|err| FacadeError::Configuration(err.to_string()))?
                    .create()
                    .map_err(|err| FacadeError::Construction(format!("node init failed: {err}")))?;
                Ok(Arc::new(spy_node(client, recorder.clone())))
            }
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Ok(Arc::new(spy_node(mem.clone(), recorder.clone()))),
            #[cfg(not(any(test, feature = "test-doubles")))]
            SpyInner::_MemoryDisabled(never, _) => match *never {},
        },
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _) => match *never {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facade_config_validate_rejects_invalid_enabled_configs_purely() {
        assert!(FacadeConfig::empty().validate().is_ok());

        #[cfg(feature = "process")]
        {
            let bad_process =
                FacadeConfig::empty().with_process(CoreMode::production(crate::process::Config {
                    allow_unbounded: false,
                    max_capture_bytes: Some(0),
                    max_timeout: None,
                }));
            assert!(matches!(
                bad_process.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }

        #[cfg(feature = "git")]
        {
            let bad_git =
                FacadeConfig::empty().with_git(super::super::config::GitConfig::production(
                    crate::process::Config {
                        allow_unbounded: false,
                        max_capture_bytes: None,
                        max_timeout: Some(std::time::Duration::from_secs(5)),
                    },
                    crate::git::GitPolicy::default()
                        .with_timeout(std::time::Duration::from_secs(30)),
                ));
            assert!(matches!(
                bad_git.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }

        #[cfg(feature = "disk")]
        {
            let bad_disk = FacadeConfig::empty().with_disk(CoreMode::production(
                crate::disk::DiskConfig::Native {
                    initial_directory: std::path::PathBuf::from("relative/path"),
                },
            ));
            assert!(matches!(
                bad_disk.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }

        #[cfg(feature = "node")]
        {
            let bad_node = FacadeConfig::empty().with_node(CoreMode::production(
                crate::node::NodeConfig::Local {
                    id: "bad/id".into(),
                },
            ));
            assert!(matches!(
                bad_node.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }
    }
}
