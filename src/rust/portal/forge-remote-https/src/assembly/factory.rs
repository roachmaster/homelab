use super::{
    config::{CertificateIdentity, ClientConfig, Credentials, Limits, ServerConfig},
    error::AssemblyError,
    tls::{identity, roots, runtime},
    validate::{validate_client_config, validate_server_shape},
};
use crate::transport::{HttpsClient, HttpsServer};
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use rustls::pki_types::ServerName;
use std::{net::SocketAddr, sync::Arc};

pub struct ClientFactory {
    config: ClientConfig,
}
pub struct ServerFactory {
    config: ServerConfig,
}
/// Validate bounded configuration shape and stage one factory. No TLS parsing,
/// runtime creation, socket or user callback occurs until Factory::create.
pub fn register_client(
    id: impl Into<String>,
    config: ClientConfig,
) -> Result<PreparedGroup<ClientFactory>, AssemblyError> {
    validate_client_config(&config)?;
    let id = id.into();
    PreparedGroup::new(id.clone(), &[&id], &[], ClientFactory { config })
        .map_err(AssemblyError::Registration)
}
pub fn register_server(
    id: impl Into<String>,
    config: ServerConfig,
) -> Result<PreparedGroup<ServerFactory>, AssemblyError> {
    let ServerConfig::LoopbackMutualTls {
        address,
        client_roots,
        credentials,
        identities,
        limits,
    } = &config;
    limits.validate()?;
    validate_server_shape(*address, false, client_roots, credentials, identities)?;
    let id = id.into();
    PreparedGroup::new(id.clone(), &[&id], &[], ServerFactory { config })
        .map_err(AssemblyError::Registration)
}
impl Factory<HttpsClient> for ClientFactory {
    type Error = AssemblyError;
    fn create(&self) -> Result<HttpsClient, AssemblyError> {
        create_client(&self.config)
    }
}
pub(crate) fn create_client(config: &ClientConfig) -> Result<HttpsClient, AssemblyError> {
    let ClientConfig::MutualTls {
        address,
        server_name,
        target,
        roots: certificates,
        credentials,
        limits,
    } = config;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let (chain, key) = identity(credentials);
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| AssemblyError::Tls)?
        .with_root_certificates(roots(certificates)?)
        .with_client_auth_cert(chain, key)
        .map_err(|_| AssemblyError::Tls)?;
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    tls.resumption = rustls::client::Resumption::disabled();
    tls.enable_early_data = false;
    Ok(HttpsClient::new(
        *address,
        ServerName::try_from(server_name.clone()).map_err(|_| AssemblyError::Configuration)?,
        target.clone(),
        Arc::new(tls),
        *limits,
        runtime()?,
    ))
}
impl Factory<HttpsServer> for ServerFactory {
    type Error = AssemblyError;
    fn create(&self) -> Result<HttpsServer, AssemblyError> {
        let ServerConfig::LoopbackMutualTls {
            address,
            client_roots,
            credentials,
            identities,
            limits,
        } = &self.config;
        create_server(*address, client_roots, credentials, identities, *limits)
    }
}
pub(crate) fn create_server(
    address: SocketAddr,
    client_roots: &[Vec<u8>],
    credentials: &Credentials,
    identities: &[CertificateIdentity],
    limits: Limits,
) -> Result<HttpsServer, AssemblyError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots(client_roots)?),
        Arc::clone(&provider),
    )
    .build()
    .map_err(|_| AssemblyError::Tls)?;
    let (chain, key) = identity(credentials);
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| AssemblyError::Tls)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(chain, key)
        .map_err(|_| AssemblyError::Tls)?;
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    tls.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    tls.send_tls13_tickets = 0;
    tls.max_early_data_size = 0;
    let runtime = runtime()?;
    let listener =
        std::net::TcpListener::bind(address).map_err(|e| AssemblyError::Bind(e.kind()))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| AssemblyError::Bind(e.kind()))?;
    Ok(HttpsServer::new(
        listener,
        Arc::new(tls),
        identities.to_vec(),
        limits,
        runtime,
    ))
}
