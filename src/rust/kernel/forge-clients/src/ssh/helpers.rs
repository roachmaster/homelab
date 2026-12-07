//! Domain transport/remote types and argument builders for `ssh`, `scp`, and `ssh-keygen`.

use super::{ScpCopyFromOptions, ScpCopyToOptions, SshExecOptions, SshKeygenLookupOptions};
use crate::process::ProcessError;
use crate::tool::{
    validate_extra_args, validate_flag_safe_token, validate_non_empty_arg, validate_non_empty_path,
};
use std::path::PathBuf;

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

/// Remote endpoint specification `[user@]host:path` for `scp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScpRemote {
    pub host: String,
    pub user: Option<String>,
    pub path: PathBuf,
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

pub(crate) fn push_exec_args(
    argv: &mut Vec<String>,
    options: &SshExecOptions,
) -> Result<(), ProcessError> {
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

    push_transport_flags(argv, &options.transport, false);
    if let Some(user) = &options.user {
        argv.push("-l".to_string());
        argv.push(user.clone());
    }
    argv.extend(options.extra_ssh_options.iter().cloned());
    argv.push(options.host.clone());
    argv.extend(options.argv.iter().cloned());
    Ok(())
}

pub(crate) fn push_scp_copy_to_args(
    argv: &mut Vec<String>,
    options: &ScpCopyToOptions,
) -> Result<(), ProcessError> {
    validate_non_empty_path("scp.source", &options.source)?;
    validate_transport(&options.transport)?;
    let remote = render_scp_remote(&options.destination)?;

    push_transport_flags(argv, &options.transport, true);
    if options.recursive {
        argv.push("-r".to_string());
    }
    argv.push("--".to_string());
    argv.push(options.source.to_string_lossy().into_owned());
    argv.push(remote);
    Ok(())
}

pub(crate) fn push_scp_copy_from_args(
    argv: &mut Vec<String>,
    options: &ScpCopyFromOptions,
) -> Result<(), ProcessError> {
    validate_transport(&options.transport)?;
    let remote = render_scp_remote(&options.source)?;
    validate_non_empty_path("scp.destination", &options.destination)?;

    push_transport_flags(argv, &options.transport, true);
    if options.recursive {
        argv.push("-r".to_string());
    }
    argv.push("--".to_string());
    argv.push(remote);
    argv.push(options.destination.to_string_lossy().into_owned());
    Ok(())
}

pub(crate) fn validate_keygen_lookup(options: &SshKeygenLookupOptions) -> Result<(), ProcessError> {
    validate_host(&options.host)?;
    validate_non_empty_path("ssh.keygen.known_hosts_file", &options.known_hosts_file)
}
