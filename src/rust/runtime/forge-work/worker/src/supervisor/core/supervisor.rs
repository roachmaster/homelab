use crate::worker::config::WorkerConfig;
use crate::worker::ports_runtime::{CommandPort, ConsumerCachePort};
use std::path::PathBuf;

pub struct SystemdSupervisor {
    pub(super) config: WorkerConfig,
    pub(super) command: Box<dyn CommandPort + Send>,
    pub(super) cgroup_root: PathBuf,
    pub(super) consumer_caches: Option<Box<dyn ConsumerCachePort + Send>>,
    pub(super) euid: u32,
}

impl SystemdSupervisor {
    pub fn new(
        config: WorkerConfig,
        command: Box<dyn CommandPort + Send>,
        consumer_caches: Option<Box<dyn ConsumerCachePort + Send>>,
    ) -> SystemdSupervisor {
        SystemdSupervisor {
            config,
            command,
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
            consumer_caches,
            euid: nix::unistd::geteuid().as_raw(),
        }
    }

    pub fn with_cgroup_root(mut self, root: PathBuf) -> SystemdSupervisor {
        self.cgroup_root = root;
        self
    }

    pub(super) fn root(&self, args: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if self.euid != 0 {
            out.extend(["/usr/bin/sudo".into(), "-n".into(), "--".into()]);
        }
        out.extend(args.iter().map(|a| a.to_string()));
        out
    }
}
