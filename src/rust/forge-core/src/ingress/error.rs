//! Ingress metadata validation and admission denial errors.

use std::{error::Error, fmt};

/// Invalid metadata is rejected even when an in-process caller constructs a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    InvalidDestination,
    InvalidVersion,
    InvalidRequestId,
    InvalidCorrelationId,
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidDestination => "invalid destination token",
            Self::InvalidVersion => "contract version must be nonzero",
            Self::InvalidRequestId => "invalid request ID token",
            Self::InvalidCorrelationId => "invalid correlation ID token",
        })
    }
}

impl Error for HeaderError {}

/// Controlled policy rejection without leaking authentication implementation data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionDenied;

impl fmt::Display for AdmissionDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("admission denied")
    }
}

impl Error for AdmissionDenied {}
