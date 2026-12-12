mod config;
mod error;
mod factory;
mod tls;
mod validate;

pub use config::{CertificateIdentity, ClientConfig, Credentials, Limits, ServerConfig};
pub use error::AssemblyError;
pub(crate) use factory::{create_client, create_server};
pub use factory::{register_client, register_server, ClientFactory, ServerFactory};
pub(crate) use validate::{validate_client_config, validate_server_shape};
