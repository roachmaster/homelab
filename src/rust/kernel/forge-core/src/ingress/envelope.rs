//! Typed request envelopes, payload classification, and responses.

use super::header::{Header, ResponseHeader};

/// A capability implements this for its enum, with one distinct kind per variant.
/// `kind` must be a pure, faithful classification, including nested variants when
/// an application sum combines capabilities. It never chooses the route.
pub trait Payload {
    type Kind: Eq;
    fn kind(&self) -> Self::Kind;
}

/// The capability owns `P`; no JSON/value-tree fallback is supplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope<P> {
    pub header: Header,
    pub payload: P,
}

impl<P> Envelope<P> {
    pub fn new(header: Header, payload: P) -> Self {
        Self { header, payload }
    }
}

/// A typed synchronous response. The core does not infer durable acceptance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response<R> {
    pub header: ResponseHeader,
    pub payload: R,
}
