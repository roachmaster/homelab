//! Validated route keys, request headers, and response headers.

use super::error::HeaderError;
use std::fmt;

/// Maximum UTF-8 byte length of a destination, request ID or correlation ID.
pub const MAX_TOKEN_BYTES: usize = 256;

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_BYTES
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// An exact allowlisted operation identity, not an executable name or DI key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RouteKey {
    destination: String,
    version: u16,
}

impl RouteKey {
    pub fn new(destination: impl Into<String>, version: u16) -> Result<Self, HeaderError> {
        let destination = destination.into();
        if !valid_token(&destination) {
            return Err(HeaderError::InvalidDestination);
        }
        if version == 0 {
            return Err(HeaderError::InvalidVersion);
        }
        Ok(Self {
            destination,
            version,
        })
    }

    pub fn destination(&self) -> &str {
        &self.destination
    }
    pub fn version(&self) -> u16 {
        self.version
    }
}

impl fmt::Display for RouteKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.destination, self.version)
    }
}

/// Validated routing and correlation metadata. Identity is deliberately absent:
/// a host supplies its verified context separately to admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    route: RouteKey,
    request_id: String,
    correlation_id: Option<String>,
}

impl Header {
    pub fn new(route: RouteKey, request_id: impl Into<String>) -> Result<Self, HeaderError> {
        let request_id = request_id.into();
        if !valid_token(&request_id) {
            return Err(HeaderError::InvalidRequestId);
        }
        Ok(Self {
            route,
            request_id,
            correlation_id: None,
        })
    }

    pub fn with_correlation_id(mut self, id: impl Into<String>) -> Result<Self, HeaderError> {
        let id = id.into();
        if !valid_token(&id) {
            return Err(HeaderError::InvalidCorrelationId);
        }
        self.correlation_id = Some(id);
        Ok(self)
    }

    pub fn route(&self) -> &RouteKey {
        &self.route
    }
    pub fn request_id(&self) -> &str {
        &self.request_id
    }
    pub fn correlation_id(&self) -> Option<&str> {
        self.correlation_id.as_deref()
    }
}

/// Response metadata copied from the admitted request, not regenerated on reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseHeader {
    route: RouteKey,
    request_id: String,
    correlation_id: Option<String>,
}

impl From<&Header> for ResponseHeader {
    fn from(header: &Header) -> Self {
        Self {
            route: header.route.clone(),
            request_id: header.request_id.clone(),
            correlation_id: header.correlation_id.clone(),
        }
    }
}

impl ResponseHeader {
    pub fn route(&self) -> &RouteKey {
        &self.route
    }
    pub fn request_id(&self) -> &str {
        &self.request_id
    }
    pub fn correlation_id(&self) -> Option<&str> {
        self.correlation_id.as_deref()
    }
}
