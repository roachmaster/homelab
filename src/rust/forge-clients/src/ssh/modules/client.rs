//! Bounded `SshClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_flag_safe_token,
    validate_non_empty_arg, validate_non_empty_path, validate_program, validate_tool_bounds,
    BoundedText, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

pub const DEFAULT_SSH_PROGRAM: &str = "ssh";
pub const DEFAULT_SCP_PROGRAM: &str = "scp";
pub const DEFAULT_SSH_KEYGEN_PROGRAM: &str = "ssh-keygen";

/// Execution policy for `SshClient` (`ssh`, `scp`, and `ssh-keygen`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshPolicy {
    pub ssh_program: String,
    pub scp_program: String,
    pub keygen_program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for SshPolicy {
    fn default() -> Self {
        Self {
            ssh_program: DEFAULT_SSH_PROGRAM.to_string(),
            scp_program: DEFAULT_SCP_PROGRAM.to_string(),
            keygen_program: DEFAULT_SSH_KEYGEN_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl SshPolicy {
    pub fn with_ssh_program(mut self, program: impl Into<String>) -> Self {
        self.ssh_program = program.into();
        self
    }

    pub fn with_scp_program(mut self, program: impl Into<String>) -> Self {
        self.scp_program = program.into();
        self
    }

    pub fn with_keygen_program(mut self, program: impl Into<String>) -> Self {
        self.keygen_program = program.into();
        self
    }

    pub fn with_max_stdout(mut self, max_stdout: usize) -> Self {
        self.max_stdout = max_stdout;
        self
    }

    pub fn with_max_stderr(mut self, max_stderr: usize) -> Self {
        self.max_stderr = max_stderr;
        self
    }

    pub fn with_env(mut self, env: EnvPolicy) -> Self {
        self.env = env;
        self
    }

    pub fn with_teardown(mut self, teardown: TeardownPolicy) -> Self {
        self.teardown = teardown;
        self
    }

    /// Pure freeze-time policy validation against the underlying `process::Config`.
    pub fn validate(&self, proc_cfg: &process::Config) -> Result<(), String> {
        validate_program("ssh.policy.ssh_program", &self.ssh_program)?;
        validate_program("ssh.policy.scp_program", &self.scp_program)?;
        validate_program("ssh.policy.keygen_program", &self.keygen_program)?;
        validate_tool_bounds(
            "ssh",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed `StrictHostKeyChecking` option for `ssh` and `scp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrictHostKeyChecking {
    Yes,
    AcceptNew,
    No,
}

impl StrictHostKeyChecking {
    fn as_option_value(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::AcceptNew => "accept-new",
            Self::No => "no",
        }
    }
}

/// Shared typed SSH transport options applied to both `ssh` and `scp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshTransportOptions {
    pub port: Option<u16>,
    pub identity_file: Option<PathBuf>,
    pub known_hosts_file: Option<PathBuf>,
    pub batch_mode: bool,
    pub strict_host_key_checking: Option<StrictHostKeyChecking>,
    pub connect_timeout_secs: Option<u64>,
}

impl Default for SshTransportOptions {
    fn default() -> Self {
        Self {
            port: None,
            identity_file: None,
            known_hosts_file: None,
            batch_mode: true,
            strict_host_key_checking: None,
            connect_timeout_secs: None,
        }
    }
}

/// Typed options for remote command execution via `ssh`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshExecOptions {
    pub host: String,
    pub user: Option<String>,
    pub transport: SshTransportOptions,
    pub extra_ssh_options: Vec<String>,
    pub argv: Vec<String>,
}

/// Remote endpoint specification `[user@]host:path` for `scp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScpRemote {
    pub host: String,
    pub user: Option<String>,
    pub path: PathBuf,
}

/// Typed options for copying a local file/directory to a remote host via `scp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScpCopyToOptions {
    pub source: PathBuf,
    pub destination: ScpRemote,
    pub transport: SshTransportOptions,
    pub recursive: bool,
}

/// Typed options for copying a remote file/directory to a local path via `scp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScpCopyFromOptions {
    pub source: ScpRemote,
    pub destination: PathBuf,
    pub transport: SshTransportOptions,
    pub recursive: bool,
}

/// Typed options for looking up a host key entry in a `known_hosts` file via `ssh-keygen -F`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshKeygenLookupOptions {
    pub host: String,
    pub known_hosts_file: PathBuf,
}

fn validate_host(host: &str) -> Result<(), ProcessError> {
    validate_flag_safe_token("ssh.host", host)?;
    if host.contains(':') || host.contains('@') {
        return Err(ProcessError::InvalidRequest(
            "ssh.host must not contain ':' or '@'".into(),
        ));
    }
    Ok(())
}

fn validate_user(user: &str) -> Result<(), ProcessError> {
    validate_flag_safe_token("ssh.user", user)?;
    if user.contains(':') || user.contains('@') {
        return Err(ProcessError::InvalidRequest(
            "ssh.user must not contain ':' or '@'".into(),
        ));
    }
    Ok(())
}

fn validate_transport(t: &SshTransportOptions) -> Result<(), ProcessError> {
    if t.port == Some(0) {
        return Err(ProcessError::InvalidRequest(
            "ssh.transport.port must be non-zero".into(),
        ));
    }
    if t.connect_timeout_secs == Some(0) {
        return Err(ProcessError::InvalidRequest(
            "ssh.transport.connect_timeout_secs must be greater than zero".into(),
        ));
    }
    if let Some(id) = &t.identity_file {
        validate_non_empty_path("ssh.transport.identity_file", id)?;
    }
    if let Some(kh) = &t.known_hosts_file {
        validate_non_empty_path("ssh.transport.known_hosts_file", kh)?;
    }
    Ok(())
}

fn push_transport_flags(argv: &mut Vec<String>, t: &SshTransportOptions, scp_port_flag: bool) {
    if let Some(port) = t.port {
        argv.push(if scp_port_flag { "-P" } else { "-p" }.to_string());
        argv.push(port.to_string());
    }
    if let Some(id) = &t.identity_file {
        argv.push("-i".to_string());
        argv.push(id.to_string_lossy().into_owned());
    }
    if t.batch_mode {
        argv.push("-o".to_string());
        argv.push("BatchMode=yes".to_string());
    }
    if let Some(kh) = &t.known_hosts_file {
        let kh_str = kh.to_string_lossy();
        let prefix = "UserKnownHostsFile=";
        let mut opt = String::with_capacity(prefix.len() + kh_str.len());
        opt.push_str(prefix);
        opt.push_str(&kh_str);
        argv.push("-o".to_string());
        argv.push(opt);
    }
    if let Some(strict) = t.strict_host_key_checking {
        let val = strict.as_option_value();
        let prefix = "StrictHostKeyChecking=";
        let mut opt = String::with_capacity(prefix.len() + val.len());
        opt.push_str(prefix);
        opt.push_str(val);
        argv.push("-o".to_string());
        argv.push(opt);
    }
    if let Some(secs) = t.connect_timeout_secs {
        let secs_str = secs.to_string();
        let prefix = "ConnectTimeout=";
        let mut opt = String::with_capacity(prefix.len() + secs_str.len());
        opt.push_str(prefix);
        opt.push_str(&secs_str);
        argv.push("-o".to_string());
        argv.push(opt);
    }
}

fn render_scp_remote(remote: &ScpRemote) -> Result<String, ProcessError> {
    validate_host(&remote.host)?;
    if let Some(user) = &remote.user {
        validate_user(user)?;
    }
    validate_non_empty_path("scp.remote.path", &remote.path)?;
    let path_str = remote.path.to_string_lossy();
    let user_len = remote.user.as_ref().map_or(0, |u| u.len() + 1);
    let mut out = String::with_capacity(user_len + remote.host.len() + 1 + path_str.len());
    if let Some(user) = &remote.user {
        out.push_str(user);
        out.push('@');
    }
    out.push_str(&remote.host);
    out.push(':');
    out.push_str(&path_str);
    Ok(out)
}

/// Bounded `ssh` / `scp` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct SshClient<P = SystemProcessClient> {
    client: P,
    policy: SshPolicy,
}

impl Default for SshClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), SshPolicy::default())
    }
}

impl SshClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: SshPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> SshClient<P> {
    pub fn new(client: P, policy: SshPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, SshPolicy::default())
    }

    pub fn policy(&self) -> &SshPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_exec_request(
        &self,
        options: &SshExecOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_host(&options.host)?;
        if let Some(user) = &options.user {
            validate_user(user)?;
        }
        validate_transport(&options.transport)?;
        validate_extra_args("ssh.extra_ssh_options", &options.extra_ssh_options)?;
        if options.argv.is_empty() {
            return Err(ProcessError::InvalidRequest(
                "ssh.argv must contain at least the remote program".into(),
            ));
        }
        validate_non_empty_arg("ssh.argv[0]", &options.argv[0])?;
        validate_extra_args("ssh.argv", &options.argv)?;

        let mut argv = Vec::new();
        argv.push(self.policy.ssh_program.clone());
        push_transport_flags(&mut argv, &options.transport, false);
        if let Some(user) = &options.user {
            argv.push("-l".to_string());
            argv.push(user.clone());
        }
        argv.extend(options.extra_ssh_options.iter().cloned());
        argv.push(options.host.clone());
        argv.extend(options.argv.iter().cloned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_scp_copy_to_request(
        &self,
        options: &ScpCopyToOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("scp.source", &options.source)?;
        validate_transport(&options.transport)?;
        let remote = render_scp_remote(&options.destination)?;

        let mut argv = Vec::new();
        argv.push(self.policy.scp_program.clone());
        push_transport_flags(&mut argv, &options.transport, true);
        if options.recursive {
            argv.push("-r".to_string());
        }
        argv.push("--".to_string());
        argv.push(options.source.to_string_lossy().into_owned());
        argv.push(remote);

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_scp_copy_from_request(
        &self,
        options: &ScpCopyFromOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_transport(&options.transport)?;
        let remote = render_scp_remote(&options.source)?;
        validate_non_empty_path("scp.destination", &options.destination)?;

        let mut argv = Vec::new();
        argv.push(self.policy.scp_program.clone());
        push_transport_flags(&mut argv, &options.transport, true);
        if options.recursive {
            argv.push("-r".to_string());
        }
        argv.push("--".to_string());
        argv.push(remote);
        argv.push(options.destination.to_string_lossy().into_owned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_keygen_lookup_request(
        &self,
        options: &SshKeygenLookupOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_host(&options.host)?;
        validate_non_empty_path("ssh.keygen.known_hosts_file", &options.known_hosts_file)?;

        let argv = vec![
            self.policy.keygen_program.clone(),
            "-F".to_string(),
            options.host.clone(),
            "-f".to_string(),
            options.known_hosts_file.to_string_lossy().into_owned(),
        ];

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }
}

impl<P> SshClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn exec(
        &self,
        options: &SshExecOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_exec_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn scp_copy_to(
        &self,
        options: &ScpCopyToOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_scp_copy_to_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn scp_copy_from(
        &self,
        options: &ScpCopyFromOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_scp_copy_from_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn keygen_lookup(
        &self,
        options: &SshKeygenLookupOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_keygen_lookup_request(options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_ssh_scp_and_keygen_lookup_argv_with_typed_transport_options() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"uname-ok\n", b"");
        mem.push_exit(0, b"", b"");
        mem.push_exit(0, b"", b"");
        mem.push_exit(0, b"github.com ssh-ed25519 AAAA\n", b"");
        let client = SshClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));

        let transport = SshTransportOptions {
            port: Some(2222),
            identity_file: Some(PathBuf::from("/etc/forge/id_ed25519")),
            known_hosts_file: Some(PathBuf::from("/etc/forge/known_hosts")),
            batch_mode: true,
            strict_host_key_checking: Some(StrictHostKeyChecking::Yes),
            connect_timeout_secs: Some(10),
        };

        client
            .exec(
                &SshExecOptions {
                    host: "gpu-host.internal".into(),
                    user: Some("forge".into()),
                    transport: transport.clone(),
                    extra_ssh_options: vec!["-T".into()],
                    argv: vec![
                        "systemctl".into(),
                        "is-active".into(),
                        "forge.service".into(),
                    ],
                },
                timeout,
            )
            .unwrap();

        client
            .scp_copy_to(
                &ScpCopyToOptions {
                    source: PathBuf::from("/tmp/artifact.tar.gz"),
                    destination: ScpRemote {
                        host: "gpu-host.internal".into(),
                        user: Some("forge".into()),
                        path: PathBuf::from("/srv/forge/artifact.tar.gz"),
                    },
                    transport: transport.clone(),
                    recursive: false,
                },
                timeout,
            )
            .unwrap();

        client
            .scp_copy_from(
                &ScpCopyFromOptions {
                    source: ScpRemote {
                        host: "gpu-host.internal".into(),
                        user: None,
                        path: PathBuf::from("/var/log/forge"),
                    },
                    destination: PathBuf::from("/tmp/logs"),
                    transport,
                    recursive: true,
                },
                timeout,
            )
            .unwrap();

        let keygen = client
            .keygen_lookup(
                &SshKeygenLookupOptions {
                    host: "github.com".into(),
                    known_hosts_file: PathBuf::from("/etc/ssh/known_hosts"),
                },
                timeout,
            )
            .unwrap();
        assert_eq!(keygen.stdout, "github.com ssh-ed25519 AAAA\n");

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 4);
        assert_eq!(
            reqs[0].argv,
            vec![
                "ssh",
                "-p",
                "2222",
                "-i",
                "/etc/forge/id_ed25519",
                "-o",
                "BatchMode=yes",
                "-o",
                "UserKnownHostsFile=/etc/forge/known_hosts",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ConnectTimeout=10",
                "-l",
                "forge",
                "-T",
                "gpu-host.internal",
                "systemctl",
                "is-active",
                "forge.service",
            ]
        );
        assert_eq!(
            reqs[1].argv,
            vec![
                "scp",
                "-P",
                "2222",
                "-i",
                "/etc/forge/id_ed25519",
                "-o",
                "BatchMode=yes",
                "-o",
                "UserKnownHostsFile=/etc/forge/known_hosts",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ConnectTimeout=10",
                "--",
                "/tmp/artifact.tar.gz",
                "forge@gpu-host.internal:/srv/forge/artifact.tar.gz",
            ]
        );
        assert_eq!(
            reqs[2].argv,
            vec![
                "scp",
                "-P",
                "2222",
                "-i",
                "/etc/forge/id_ed25519",
                "-o",
                "BatchMode=yes",
                "-o",
                "UserKnownHostsFile=/etc/forge/known_hosts",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ConnectTimeout=10",
                "-r",
                "--",
                "gpu-host.internal:/var/log/forge",
                "/tmp/logs",
            ]
        );
        assert_eq!(
            reqs[3].argv,
            vec![
                "ssh-keygen",
                "-F",
                "github.com",
                "-f",
                "/etc/ssh/known_hosts",
            ]
        );
    }

    #[test]
    fn rejects_empty_remote_argv_and_flag_like_host_purely() {
        let mem = MemoryProcessClient::new();
        let client = SshClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.exec(
                &SshExecOptions {
                    host: "good-host".into(),
                    argv: Vec::new(),
                    ..SshExecOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.exec(
                &SshExecOptions {
                    host: "-oProxyCommand=bad".into(),
                    argv: vec!["true".into()],
                    ..SshExecOptions::default()
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
