//! Typed configuration, canonical HTTPS preview origin validation, and private
//! bearer-token loading for `StudioRelay`.

use serde::Deserialize;
use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Typed configuration for the loopback Studio `/v1/dispatch` relay.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioConfig {
    pub endpoint: SocketAddr,
    pub token_file: PathBuf,
    pub preview_origin: String,
}

/// Configuration or token-file error raised while validating or building `StudioRelay`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayConfigError {
    InvalidPreviewOrigin(&'static str),
    InvalidEndpoint,
    TokenFileNotPrivate,
    InvalidTokenFile,
}

impl fmt::Display for RelayConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPreviewOrigin(msg) => f.write_str(msg),
            Self::InvalidEndpoint => {
                f.write_str("Studio requires a loopback endpoint and an absolute token path")
            }
            Self::TokenFileNotPrivate => f.write_str("Studio token file must be private"),
            Self::InvalidTokenFile => f.write_str("invalid Studio token file"),
        }
    }
}

impl Error for RelayConfigError {}

/// A deliberately narrow canonical HTTPS origin: ASCII DNS name, optionally a
/// non-default port. No URL normalization, userinfo, path, or forwarded metadata.
pub fn https_authority(origin: &str) -> Result<&str, RelayConfigError> {
    let invalid =
        || RelayConfigError::InvalidPreviewOrigin("canonical HTTPS public origin required");
    let authority = origin.strip_prefix("https://").ok_or_else(invalid)?;
    if origin.len() > 256 {
        return Err(invalid());
    }
    let name = match authority.split_once(':') {
        Some((name, port)) => {
            let number = port.parse::<u16>().map_err(|_| invalid())?;
            if number == 0 || number == 443 || number.to_string() != port {
                return Err(invalid());
            }
            name
        }
        None => authority,
    };
    // Browsers parse numeric final labels as IPv4, including legacy decimal,
    // octal and hexadecimal forms that std::net::IpAddr does not recognize.
    // Match WHATWG's ends-in-a-number check without normalizing trusted input:
    // https://url.spec.whatwg.org/#ends-in-a-number-checker
    let last_label = name.rsplit('.').next().unwrap_or_default();
    let numeric_last_label = !last_label.is_empty()
        && (last_label.bytes().all(|b| b.is_ascii_digit())
            || last_label
                .strip_prefix("0x")
                .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit())));
    if name.is_empty()
        || name.len() > 253
        || numeric_last_label
        || !name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return Err(invalid());
    }
    Ok(authority)
}

impl StudioConfig {
    /// Pure configuration validation without filesystem or network I/O.
    pub fn validate(&self) -> Result<(), RelayConfigError> {
        https_authority(&self.preview_origin)?;
        if !self.endpoint.ip().is_loopback()
            || self.endpoint.port() == 0
            || !self.token_file.is_absolute()
        {
            return Err(RelayConfigError::InvalidEndpoint);
        }
        Ok(())
    }
}

pub(super) fn load_token_file(path: &Path) -> Result<String, RelayConfigError> {
    let file = File::open(path).map_err(|_| RelayConfigError::InvalidTokenFile)?;
    let metadata = file
        .metadata()
        .map_err(|_| RelayConfigError::InvalidTokenFile)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(RelayConfigError::TokenFileNotPrivate);
        }
    }
    if !metadata.is_file() || metadata.len() > 130 {
        return Err(RelayConfigError::InvalidTokenFile);
    }
    let mut raw = String::new();
    file.take(131)
        .read_to_string(&mut raw)
        .map_err(|_| RelayConfigError::InvalidTokenFile)?;
    let token = raw.trim_end_matches(['\r', '\n']);
    if !(32..=128).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(RelayConfigError::InvalidTokenFile);
    }
    Ok(token.into())
}
