use super::{config::Credentials, error::AssemblyError};
use rustls::{
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    RootCertStore,
};

pub(super) fn bounded_certificates(values: &[Vec<u8>]) -> bool {
    !values.is_empty()
        && values.len() <= 8
        && values.iter().all(|v| !v.is_empty() && v.len() <= 16_384)
}
pub(super) fn validate_credentials(credentials: &Credentials) -> bool {
    bounded_certificates(&credentials.certificate_chain)
        && !credentials.private_key_pkcs8.is_empty()
        && credentials.private_key_pkcs8.len() <= 16_384
}
pub(super) fn roots(values: &[Vec<u8>]) -> Result<RootCertStore, AssemblyError> {
    let mut roots = RootCertStore::empty();
    for value in values {
        roots
            .add(CertificateDer::from(value.clone()))
            .map_err(|_| AssemblyError::Tls)?;
    }
    Ok(roots)
}
pub(super) fn identity(
    credentials: &Credentials,
) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
    (
        credentials
            .certificate_chain
            .iter()
            .cloned()
            .map(CertificateDer::from)
            .collect(),
        PrivatePkcs8KeyDer::from(credentials.private_key_pkcs8.clone()).into(),
    )
}
pub(super) fn runtime() -> Result<tokio::runtime::Runtime, AssemblyError> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(AssemblyError::Runtime);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| AssemblyError::Runtime)
}
