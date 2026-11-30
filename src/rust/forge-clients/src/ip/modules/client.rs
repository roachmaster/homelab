//! Bounded `IpClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_flag_safe_token,
    validate_program, validate_tool_bounds, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::sync::Arc;

/// Default `ip` executable name resolved by the process host.
pub const DEFAULT_IP_PROGRAM: &str = "ip";

/// Execution policy for `IpClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpPolicy {
    pub program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for IpPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_IP_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl IpPolicy {
    pub fn with_program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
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
        validate_program("ip.policy.program", &self.program)?;
        validate_tool_bounds(
            "ip",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Target link administrative state for `ip link set`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpLinkState {
    Up,
    Down,
}

impl IpLinkState {
    fn as_flag(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// Typed options for `ip addr show`, `ip link show`, and `ip route show`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IpInterfaceFilter {
    pub interface: Option<String>,
    pub extra_args: Vec<String>,
}

/// Typed options for `ip addr add` and `ip addr del`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpAddrModifyOptions {
    pub interface: String,
    pub address: String,
    pub extra_args: Vec<String>,
}

/// Typed options for `ip link set dev <interface> <up|down>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpLinkSetOptions {
    pub interface: String,
    pub state: IpLinkState,
    pub extra_args: Vec<String>,
}

/// Bounded `ip` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct IpClient<P = SystemProcessClient> {
    client: P,
    policy: IpPolicy,
}

impl Default for IpClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), IpPolicy::default())
    }
}

impl IpClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: IpPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> IpClient<P> {
    pub fn new(client: P, policy: IpPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, IpPolicy::default())
    }

    pub fn policy(&self) -> &IpPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_show_request(
        &self,
        object: &str,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if let Some(iface) = &options.interface {
            validate_flag_safe_token("ip.interface", iface)?;
        }
        validate_extra_args("ip.extra_args", &options.extra_args)?;

        let mut argv = vec![
            self.policy.program.clone(),
            object.to_string(),
            "show".to_string(),
        ];
        if let Some(iface) = &options.interface {
            argv.push("dev".to_string());
            argv.push(iface.clone());
        }
        argv.extend(options.extra_args.iter().cloned());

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

    pub fn build_addr_modify_request(
        &self,
        verb: &str,
        options: &IpAddrModifyOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("ip.addr.interface", &options.interface)?;
        validate_flag_safe_token("ip.addr.address", &options.address)?;
        validate_extra_args("ip.addr.extra_args", &options.extra_args)?;

        let mut argv = vec![
            self.policy.program.clone(),
            "addr".to_string(),
            verb.to_string(),
            options.address.clone(),
            "dev".to_string(),
            options.interface.clone(),
        ];
        argv.extend(options.extra_args.iter().cloned());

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

    pub fn build_link_set_request(
        &self,
        options: &IpLinkSetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_flag_safe_token("ip.link.interface", &options.interface)?;
        validate_extra_args("ip.link.extra_args", &options.extra_args)?;

        let mut argv = vec![
            self.policy.program.clone(),
            "link".to_string(),
            "set".to_string(),
            "dev".to_string(),
            options.interface.clone(),
            options.state.as_flag().to_string(),
        ];
        argv.extend(options.extra_args.iter().cloned());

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

impl<P> IpClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn addr_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_show_request("addr", options, timeout)?;
        self.client.execute(req)
    }

    pub fn addr_add(
        &self,
        options: &IpAddrModifyOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_addr_modify_request("add", options, timeout)?;
        self.client.execute(req)
    }

    pub fn addr_del(
        &self,
        options: &IpAddrModifyOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_addr_modify_request("del", options, timeout)?;
        self.client.execute(req)
    }

    pub fn link_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_show_request("link", options, timeout)?;
        self.client.execute(req)
    }

    pub fn link_set(
        &self,
        options: &IpLinkSetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_link_set_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn route_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_show_request("route", options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use std::time::Duration;

    #[test]
    fn builds_exact_ip_argv_for_addr_link_and_route_ops() {
        let mem = MemoryProcessClient::new();
        for _ in 0..6 {
            mem.push_exit(0, b"ok\n", b"");
        }
        let client = IpClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        client
            .addr_show(
                &IpInterfaceFilter {
                    interface: Some("eth0".into()),
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        client
            .addr_add(
                &IpAddrModifyOptions {
                    interface: "eth0".into(),
                    address: "10.0.0.2/24".into(),
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        client
            .addr_del(
                &IpAddrModifyOptions {
                    interface: "eth0".into(),
                    address: "10.0.0.2/24".into(),
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();
        client
            .link_show(&IpInterfaceFilter::default(), timeout)
            .unwrap();
        client
            .link_set(
                &IpLinkSetOptions {
                    interface: "lo".into(),
                    state: IpLinkState::Up,
                    extra_args: vec!["mtu".into(), "1500".into()],
                },
                timeout,
            )
            .unwrap();
        client
            .route_show(
                &IpInterfaceFilter {
                    interface: Some("eth0".into()),
                    extra_args: vec!["table".into(), "main".into()],
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 6);
        assert_eq!(reqs[0].argv, vec!["ip", "addr", "show", "dev", "eth0"]);
        assert_eq!(
            reqs[1].argv,
            vec!["ip", "addr", "add", "10.0.0.2/24", "dev", "eth0"]
        );
        assert_eq!(
            reqs[2].argv,
            vec!["ip", "addr", "del", "10.0.0.2/24", "dev", "eth0"]
        );
        assert_eq!(reqs[3].argv, vec!["ip", "link", "show"]);
        assert_eq!(
            reqs[4].argv,
            vec!["ip", "link", "set", "dev", "lo", "up", "mtu", "1500"]
        );
        assert_eq!(
            reqs[5].argv,
            vec!["ip", "route", "show", "dev", "eth0", "table", "main"]
        );
    }

    #[test]
    fn rejects_empty_or_flag_like_interface_and_address_purely() {
        let mem = MemoryProcessClient::new();
        let client = IpClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.link_set(
                &IpLinkSetOptions {
                    interface: "-bad".into(),
                    state: IpLinkState::Down,
                    extra_args: Vec::new(),
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.addr_add(
                &IpAddrModifyOptions {
                    interface: "lo".into(),
                    address: "".into(),
                    extra_args: Vec::new(),
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
