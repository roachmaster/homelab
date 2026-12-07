use forge_core::bootstrap::RegistrationError;
use std::{error::Error, fmt};

#[derive(Debug)]
pub enum AssemblyError {
    Configuration,
    Tls,
    Runtime,
    Bind(std::io::ErrorKind),
    Registration(RegistrationError),
}
impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration => f.write_str("invalid HTTPS adapter configuration"),
            Self::Tls => f.write_str("invalid TLS trust or identity material"),
            Self::Runtime => f.write_str("cannot construct private HTTPS runtime"),
            Self::Bind(kind) => write!(f, "cannot bind loopback listener: {kind:?}"),
            Self::Registration(e) => e.fmt(f),
        }
    }
}
impl Error for AssemblyError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        if let Self::Registration(e) = self {
            Some(e)
        } else {
            None
        }
    }
}
