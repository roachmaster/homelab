//! Single-owner `/forge/v1/dispatch` bridge wrapping `forge_core::bridge::Bridge`.

use super::protocol::{
    parse_dispatch_head, DispatchConfig, DispatchContext, DispatchHead, DispatchReply,
    CONTRACT_VERSION,
};
use crate::{
    http::{Rejection, Request, Response},
    session::Session,
};
use forge_core::bridge::{
    Bridge as CoreBridge, DispatchError, DuplicateRoute, Registry, RegistryBuilder,
};
use forge_core::ingress::{
    AdmissionDenied, AdmissionPolicy, Envelope, Header, HeaderError, Payload, RouteKey,
};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    error::Error,
    fmt,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

/// Typed assembly error returned when registering routes on [`BridgeBuilder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchBuildError {
    InvalidRoute(HeaderError),
    DuplicateRoute(DuplicateRoute),
}

impl fmt::Display for DispatchBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRoute(error) => write!(f, "invalid dispatch route: {error}"),
            Self::DuplicateRoute(error) => write!(f, "duplicate dispatch route: {error}"),
        }
    }
}

impl Error for DispatchBuildError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidRoute(error) => Some(error),
            Self::DuplicateRoute(error) => Some(error),
        }
    }
}

impl From<HeaderError> for DispatchBuildError {
    fn from(error: HeaderError) -> Self {
        Self::InvalidRoute(error)
    }
}

impl From<DuplicateRoute> for DispatchBuildError {
    fn from(error: DuplicateRoute) -> Self {
        Self::DuplicateRoute(error)
    }
}

struct BoxedAdmission(Box<dyn Fn(&Header, &DispatchContext) -> Result<(), AdmissionDenied>>);

impl AdmissionPolicy<DispatchContext> for BoxedAdmission {
    fn admit(&self, header: &Header, context: &DispatchContext) -> Result<(), AdmissionDenied> {
        (self.0)(header, context)
    }
}

/// Construction-only builder for a frozen `/forge/v1/dispatch` [`Bridge`].
pub struct BridgeBuilder<P: Payload, E = serde_json::Value> {
    registry: RegistryBuilder<'static, P, DispatchContext, DispatchReply<E>, Rejection>,
}

impl<P: Payload, E> Default for BridgeBuilder<P, E> {
    fn default() -> Self {
        Self {
            registry: RegistryBuilder::new(),
        }
    }
}

impl<P: Payload, E> BridgeBuilder<P, E> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a handler for an explicit [`RouteKey`] and expected payload variant kind.
    pub fn register<F>(
        &mut self,
        route: RouteKey,
        expected: P::Kind,
        handler: F,
    ) -> Result<&mut Self, DispatchBuildError>
    where
        F: Fn(P, &DispatchContext) -> Result<DispatchReply<E>, Rejection> + 'static,
    {
        self.registry.register(route, expected, handler)?;
        Ok(self)
    }

    /// Register a contract-version-1 destination and expected payload variant kind.
    pub fn register_route<F>(
        &mut self,
        destination: impl Into<String>,
        expected: P::Kind,
        handler: F,
    ) -> Result<&mut Self, DispatchBuildError>
    where
        F: Fn(P, &DispatchContext) -> Result<DispatchReply<E>, Rejection> + 'static,
    {
        let route = RouteKey::new(destination, CONTRACT_VERSION)?;
        self.register(route, expected, handler)
    }

    /// Freeze route membership and bind the host-supplied admission policy.
    pub fn build<A>(self, admission: A) -> Bridge<P, E>
    where
        A: Fn(&Header, &DispatchContext) -> Result<(), AdmissionDenied> + 'static,
    {
        Bridge::new(self.registry.freeze(), admission)
    }
}

/// Single-owner `/forge/v1/dispatch` bridge parameterized by typed command
/// payload `P` and reply event type `E`.
///
/// Wraps [`forge_core::bridge::Bridge`] with the canonical web-host
/// [`DispatchContext`], [`DispatchReply`], and [`Rejection`] error mapping so
/// every Forge UI host shares one header-routed, admission-checked dispatch core.
pub struct Bridge<P: Payload, E = serde_json::Value> {
    inner: CoreBridge<'static, P, DispatchContext, DispatchReply<E>, Rejection, BoxedAdmission>,
}

impl<P: Payload, E> Bridge<P, E> {
    /// Create a construction-only [`BridgeBuilder`].
    pub fn builder() -> BridgeBuilder<P, E> {
        BridgeBuilder::new()
    }

    /// Construct a bridge from an already-frozen [`Registry`] and admission policy.
    pub fn new<A>(
        registry: Registry<'static, P, DispatchContext, DispatchReply<E>, Rejection>,
        admission: A,
    ) -> Self
    where
        A: Fn(&Header, &DispatchContext) -> Result<(), AdmissionDenied> + 'static,
    {
        Self {
            inner: CoreBridge::new(registry, BoxedAdmission(Box::new(admission))),
        }
    }

    /// Dispatch a typed command envelope through mandatory admission and variant checks.
    pub fn dispatch(
        &self,
        header: Header,
        payload: P,
        context: &DispatchContext,
    ) -> Result<DispatchReply<E>, Rejection> {
        self.inner
            .dispatch(Envelope::new(header, payload), context)
            .map(|response| response.payload)
            .map_err(map_dispatch_error)
    }
}

impl<P, E> Bridge<P, E>
where
    P: Payload + DeserializeOwned,
    E: Serialize,
{
    /// Deserialize a JSON command body, dispatch through the bridge, and
    /// serialize the bounded HTTP [`Response`] (propagating `Set-Cookie`).
    pub fn dispatch_json(
        &self,
        header: Header,
        body: &[u8],
        context: &DispatchContext,
        max_response_bytes: usize,
    ) -> Result<Response, Rejection> {
        let payload: P = serde_json::from_slice(body).map_err(|_| Rejection::Invalid)?;
        let reply = self.dispatch(header, payload, context)?;
        reply.into_response(max_response_bytes)
    }

    /// End-to-end `/forge/v1/dispatch` HTTP request handling using a caller-supplied
    /// context constructor.
    pub fn handle_http_with<'req, F>(
        &self,
        request: &'req Request,
        config: &DispatchConfig<'_>,
        stop: &AtomicBool,
        deadline: Instant,
        make_context: F,
    ) -> Result<Response, Rejection>
    where
        F: FnOnce(DispatchHead<'req>) -> (Header, DispatchContext),
    {
        let head = parse_dispatch_head(request, config)?;
        let (header, context) = make_context(head);
        if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(Rejection::Unavailable);
        }
        self.dispatch_json(header, &request.body, &context, config.max_response_bytes)
    }

    /// End-to-end `/forge/v1/dispatch` HTTP request handling backed directly by [`Session`].
    pub fn handle_http<B>(
        &self,
        request: &Request,
        config: &DispatchConfig<'_>,
        session: &Session<B>,
        stop: &AtomicBool,
        deadline: Instant,
    ) -> Result<Response, Rejection> {
        self.handle_http_with(request, config, stop, deadline, |head| {
            head.into_session_context(session, deadline)
        })
    }
}

/// Map a [`forge_core::bridge::DispatchError`] into a bounded HTTP [`Rejection`].
pub fn map_dispatch_error(error: DispatchError<Rejection>) -> Rejection {
    match error {
        DispatchError::Admission(_) => Rejection::Denied,
        DispatchError::Handler(rejection) => rejection,
        DispatchError::UnknownRoute(_) | DispatchError::PayloadMismatch(_) => Rejection::Invalid,
    }
}
