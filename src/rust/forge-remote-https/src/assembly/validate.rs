use super::{
    config::{CertificateIdentity, ClientConfig, Credentials},
    error::AssemblyError,
    tls::{bounded_certificates, validate_credentials},
};
use forge_remote::valid_token;
use rustls::pki_types::ServerName;
use std::net::SocketAddr;

pub(crate) fn validate_server_shape(
    address: SocketAddr,
    allow_non_loopback: bool,
    client_roots: &[Vec<u8>],
    credentials: &Credentials,
    identities: &[CertificateIdentity],
) -> Result<(), AssemblyError> {
    if (!allow_non_loopback && !address.ip().is_loopback())
        || !bounded_certificates(client_roots)
        || !validate_credentials(credentials)
        || identities.is_empty()
        || identities.len() > 32
    {
        return Err(AssemblyError::Configuration);
    }
    for (i, entry) in identities.iter().enumerate() {
        if !valid_token(&entry.subject)
            || entry.certificate_der.is_empty()
            || entry.certificate_der.len() > 16_384
            || identities[..i]
                .iter()
                .any(|old| old.certificate_der == entry.certificate_der)
        {
            return Err(AssemblyError::Configuration);
        }
    }
    Ok(())
}

pub(crate) fn validate_client_config(config: &ClientConfig) -> Result<(), AssemblyError> {
    let ClientConfig::MutualTls {
        address,
        server_name,
        roots,
        credentials,
        limits,
        ..
    } = config;
    limits.validate()?;
    if address.port() == 0
        || server_name.is_empty()
        || server_name.len() > 253
        || ServerName::try_from(server_name.clone()).is_err()
        || !bounded_certificates(roots)
        || !validate_credentials(credentials)
    {
        return Err(AssemblyError::Configuration);
    }
    Ok(())
}
