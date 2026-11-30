//! Bounded `ip` (iproute2) client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `ip` client is enabled in `FacadeConfig`.
pub const IP_BINDING: &str = "forge.clients.ip";
/// Registry group identifier for standalone `ip::register`.
pub const IP_GROUP_ID: &str = "forge.clients.ip";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_ip, MemoryIpClient};
pub use modules::boot::{register, register_with, spy_ip, IpFactory, IpSpyClient};
pub use modules::client::{
    IpAddrModifyOptions, IpClient, IpInterfaceFilter, IpLinkSetOptions, IpLinkState, IpPolicy,
    DEFAULT_IP_PROGRAM,
};
pub use modules::ops::{BoxedIpClient, IpOps};
