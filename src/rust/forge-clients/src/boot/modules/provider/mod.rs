//! Runtime facade bundle ([`Clients`]), [`FacadeFactory`], [`FacadeProvider`],
//! and effect-free `register(config)` staged before `Registry::freeze()`.

#[cfg(any(
    feature = "process",
    feature = "disk",
    feature = "node",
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
use super::config::FacadeError;
#[cfg(test)]
#[allow(unused_imports)]
use super::config::{CoreMode, FacadeConfig};
use std::fmt;
#[cfg(any(
    feature = "process",
    feature = "disk",
    feature = "node",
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
use std::sync::Arc;

#[cfg(feature = "apt")]
use crate::apt::{AptOps, APT_BINDING};
#[cfg(feature = "cargo")]
use crate::cargo::{CargoOps, CARGO_BINDING};
#[cfg(feature = "disk")]
use crate::disk::{DiskOps, DISK_BINDING};
#[cfg(feature = "fifo")]
use crate::fifo::{FifoOps, FIFO_BINDING};
#[cfg(feature = "gh")]
use crate::gh::{GhOps, GH_BINDING};
#[cfg(feature = "git")]
use crate::git::{GitOps, GIT_BINDING};
#[cfg(feature = "gpg")]
use crate::gpg::{GpgOps, GPG_BINDING};
#[cfg(feature = "ip")]
use crate::ip::{IpOps, IP_BINDING};
#[cfg(feature = "kill")]
use crate::kill::{KillOps, KILL_BINDING};
#[cfg(feature = "make")]
use crate::make::{MakeOps, MAKE_BINDING};
#[cfg(feature = "node")]
use crate::node::{NodeOps, NODE_BINDING};
#[cfg(feature = "nodejs")]
use crate::nodejs::{NodeJsOps, NODEJS_BINDING};
#[cfg(feature = "pg")]
use crate::pg::{PgOps, PG_BINDING};
#[cfg(feature = "process")]
use crate::process::{ProcessOps, PROCESS_BINDING};
#[cfg(feature = "procps")]
use crate::procps::{ProcpsOps, PROCPS_BINDING};
#[cfg(feature = "python")]
use crate::python::{PythonOps, PYTHON_BINDING};
#[cfg(feature = "rclone")]
use crate::rclone::{RcloneOps, RCLONE_BINDING};
#[cfg(feature = "rustc")]
use crate::rustc::{RustcOps, RUSTC_BINDING};
#[cfg(feature = "ss")]
use crate::ss::{SsOps, SS_BINDING};
#[cfg(feature = "ssh")]
use crate::ssh::{SshOps, SSH_BINDING};
#[cfg(feature = "systemd")]
use crate::systemd::{SystemdOps, SYSTEMD_BINDING};
#[cfg(feature = "trunk")]
use crate::trunk::{TrunkOps, TRUNK_BINDING};
#[cfg(feature = "uname")]
use crate::uname::{UnameOps, UNAME_BINDING};

/// Registry group identity for `forge_clients::boot`.
pub const GROUP_ID: &str = "forge.clients";

/// Root binding always published when `forge_clients::boot::register` succeeds.
pub const FACADE_BINDING: &str = "forge.clients.facade";

/// Boot-assembled collection of enabled `forge-clients` trait facades.
#[derive(Default)]
pub struct Clients {
    #[cfg(feature = "process")]
    pub(super) process: Option<Arc<dyn ProcessOps>>,
    #[cfg(feature = "git")]
    pub(super) git: Option<Arc<dyn GitOps>>,
    #[cfg(feature = "cargo")]
    pub(super) cargo: Option<Arc<dyn CargoOps>>,
    #[cfg(feature = "make")]
    pub(super) make: Option<Arc<dyn MakeOps>>,
    #[cfg(feature = "nodejs")]
    pub(super) nodejs: Option<Arc<dyn NodeJsOps>>,
    #[cfg(feature = "pg")]
    pub(super) pg: Option<Arc<dyn PgOps>>,
    #[cfg(feature = "systemd")]
    pub(super) systemd: Option<Arc<dyn SystemdOps>>,
    #[cfg(feature = "ssh")]
    pub(super) ssh: Option<Arc<dyn SshOps>>,
    #[cfg(feature = "rclone")]
    pub(super) rclone: Option<Arc<dyn RcloneOps>>,
    #[cfg(feature = "trunk")]
    pub(super) trunk: Option<Arc<dyn TrunkOps>>,
    #[cfg(feature = "python")]
    pub(super) python: Option<Arc<dyn PythonOps>>,
    #[cfg(feature = "rustc")]
    pub(super) rustc: Option<Arc<dyn RustcOps>>,
    #[cfg(feature = "ip")]
    pub(super) ip: Option<Arc<dyn IpOps>>,
    #[cfg(feature = "fifo")]
    pub(super) fifo: Option<Arc<dyn FifoOps>>,
    #[cfg(feature = "kill")]
    pub(super) kill: Option<Arc<dyn KillOps>>,
    #[cfg(feature = "gh")]
    pub(super) gh: Option<Arc<dyn GhOps>>,
    #[cfg(feature = "procps")]
    pub(super) procps: Option<Arc<dyn ProcpsOps>>,
    #[cfg(feature = "ss")]
    pub(super) ss: Option<Arc<dyn SsOps>>,
    #[cfg(feature = "gpg")]
    pub(super) gpg: Option<Arc<dyn GpgOps>>,
    #[cfg(feature = "apt")]
    pub(super) apt: Option<Arc<dyn AptOps>>,
    #[cfg(feature = "uname")]
    pub(super) uname: Option<Arc<dyn UnameOps>>,
    #[cfg(feature = "disk")]
    pub(super) disk: Option<Arc<dyn DiskOps>>,
    #[cfg(feature = "node")]
    pub(super) node: Option<Arc<dyn NodeOps>>,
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

mod facade;

pub use facade::{register, FacadeFactory, FacadeProvider};

#[cfg(test)]
#[path = "../provider_test.rs"]
mod tests;
