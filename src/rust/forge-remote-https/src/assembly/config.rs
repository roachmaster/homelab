use super::error::AssemblyError;
use forge_remote::Target;
use std::{fmt, net::SocketAddr, time::Duration};

/// Explicit in-memory DER material. PKCS#8 private keys are never logged or read
/// from environment/files by this library. Production provisioning is outside
/// this slice; callers must protect their own input and its lifetime.
#[derive(Clone)]
pub struct Credentials {
    pub certificate_chain: Vec<Vec<u8>>,
    pub private_key_pkcs8: Vec<u8>,
}
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(<redacted>)")
    }
}
/// Exact verified leaf certificate -> stable subject mapping. Mapping a leaf does
/// not itself trust its chain or authorize an operation.
#[derive(Clone, Debug)]
pub struct CertificateIdentity {
    pub certificate_der: Vec<u8>,
    pub subject: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_body_bytes: usize,
    pub connection_timeout: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_body_bytes: 4096,
            connection_timeout: Duration::from_secs(5),
        }
    }
}
impl Limits {
    pub(crate) fn validate(self) -> Result<Self, AssemblyError> {
        if !(256..=65_536).contains(&self.max_body_bytes)
            || self.connection_timeout.is_zero()
            || self.connection_timeout > Duration::from_secs(30)
        {
            return Err(AssemblyError::Configuration);
        }
        Ok(self)
    }
}
#[derive(Clone, Debug)]
pub enum ClientConfig {
    MutualTls {
        address: SocketAddr,
        server_name: String,
        target: Target,
        roots: Vec<Vec<u8>>,
        credentials: Credentials,
        limits: Limits,
    },
}
#[derive(Clone, Debug)]
pub enum ServerConfig {
    LoopbackMutualTls {
        address: SocketAddr,
        client_roots: Vec<Vec<u8>>,
        credentials: Credentials,
        identities: Vec<CertificateIdentity>,
        limits: Limits,
    },
}
