//! Composed dyn-compatible [`IpOps`] trait.

use super::client::{IpAddrModifyOptions, IpClient, IpInterfaceFilter, IpLinkSetOptions, IpPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedIpClient = IpClient<SharedProcessIo>;

pub trait IpOps: Send + Sync {
    fn policy(&self) -> &IpPolicy;

    fn addr_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn addr_add(
        &self,
        options: &IpAddrModifyOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn addr_del(
        &self,
        options: &IpAddrModifyOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn link_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn link_set(
        &self,
        options: &IpLinkSetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn route_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> IpOps for IpClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &IpPolicy {
        self.policy()
    }

    fn addr_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.addr_show(options, timeout)
    }

    fn addr_add(
        &self,
        options: &IpAddrModifyOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.addr_add(options, timeout)
    }

    fn addr_del(
        &self,
        options: &IpAddrModifyOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.addr_del(options, timeout)
    }

    fn link_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.link_show(options, timeout)
    }

    fn link_set(
        &self,
        options: &IpLinkSetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.link_set(options, timeout)
    }

    fn route_show(
        &self,
        options: &IpInterfaceFilter,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.route_show(options, timeout)
    }
}
