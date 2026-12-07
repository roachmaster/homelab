//! Canonical `/forge/v1/dispatch` wire headers, trust-boundary context,
//! session admission helpers, and bounded JSON reply framing.

use crate::{
    http::{LimitedBytes, Rejection, Request, Response},
    session::{Session, SessionAuth, DEFAULT_COOKIE_NAME, DEFAULT_CSRF_HEADER},
};
use forge_core::ingress::{AdmissionDenied, Header, RouteKey};
use serde::Serialize;
use std::time::Instant;

/// Canonical single front-door HTTP dispatch path.
pub const DISPATCH_PATH: &str = "/forge/v1/dispatch";

/// Canonical `Forge-Envelope-Version` header value.
pub const ENVELOPE_VERSION: &str = "1";

/// Canonical `Forge-Contract-Version` numeric version.
pub const CONTRACT_VERSION: u16 = 1;

/// Canonical `Forge-Contract-Version` header value.
pub const CONTRACT_VERSION_HEADER: &str = "1";

/// Built-in destination for opening a pairing-authenticated browser session.
pub const SESSION_OPEN_DESTINATION: &str = "ui.session.open";

/// Built-in destination for resuming an active or trusted-proxy browser session.
pub const SESSION_RESUME_DESTINATION: &str = "ui.session.resume";

/// Closed allowlist of lowercased `forge-*` HTTP headers accepted on `/forge/v1/dispatch`.
pub const ALLOWED_FORGE_HEADERS: &[&str] = &[
    "forge-destination",
    "forge-request-id",
    "forge-envelope-version",
    "forge-contract-version",
    "forge-target-node",
    "forge-target-incarnation",
    "forge-expires-unix-ms",
    "forge-csrf",
];

/// Headers permitted only on target-bound destinations (e.g. remote node calls).
pub const TARGET_ONLY_HEADERS: &[&str] = &[
    "forge-target-node",
    "forge-target-incarnation",
    "forge-expires-unix-ms",
];

/// Configuration governing HTTP `/forge/v1/dispatch` header parsing and response bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatchConfig<'a> {
    pub origin: &'a str,
    pub cookie_name: &'a str,
    pub csrf_header: &'a str,
    pub target_destinations: &'a [&'a str],
    pub max_response_bytes: usize,
}

impl<'a> DispatchConfig<'a> {
    /// Create a dispatch configuration with default cookie (`forge_ui`), default
    /// CSRF header (`forge-csrf`), and no target-bound destinations.
    pub const fn new(origin: &'a str, max_response_bytes: usize) -> Self {
        Self {
            origin,
            cookie_name: DEFAULT_COOKIE_NAME,
            csrf_header: DEFAULT_CSRF_HEADER,
            target_destinations: &[],
            max_response_bytes,
        }
    }

    /// Specify destinations that require `Forge-Target-Node`,
    /// `Forge-Target-Incarnation`, and `Forge-Expires-Unix-Ms` headers.
    pub const fn with_target_destinations(mut self, destinations: &'a [&'a str]) -> Self {
        self.target_destinations = destinations;
        self
    }

    /// Override the session cookie name and CSRF header name.
    pub const fn with_session_headers(
        mut self,
        cookie_name: &'a str,
        csrf_header: &'a str,
    ) -> Self {
        self.cookie_name = cookie_name;
        self.csrf_header = csrf_header;
        self
    }

    /// Return whether `destination` requires target and expiry headers.
    pub fn requires_target(&self, destination: &str) -> bool {
        self.target_destinations.contains(&destination)
    }
}

/// Validated `/forge/v1/dispatch` request envelope metadata extracted from an HTTP [`Request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchHead<'a> {
    pub header: Header,
    pub cookie: Option<&'a str>,
    pub csrf: Option<&'a str>,
    pub target: Option<(String, String)>,
    pub expiry: Option<u64>,
}

impl DispatchHead<'_> {
    /// Borrow the validated route destination string.
    pub fn destination(&self) -> &str {
        self.header.route().destination()
    }

    /// Borrow the validated request identifier string.
    pub fn request_id(&self) -> &str {
        self.header.request_id()
    }

    /// Construct a host-verified [`DispatchContext`] against a [`Session`] and
    /// return the owned [`Header`] alongside it.
    pub fn into_session_context<B>(
        self,
        session: &Session<B>,
        deadline: Instant,
    ) -> (Header, DispatchContext) {
        self.into_session_context_at(session, Instant::now(), deadline)
    }

    /// Like [`Self::into_session_context`] using an explicit clock reading `now`.
    pub fn into_session_context_at<B>(
        self,
        session: &Session<B>,
        now: Instant,
        deadline: Instant,
    ) -> (Header, DispatchContext) {
        let request_id = self.header.request_id().to_owned();
        let context = DispatchContext {
            authenticated: session.authenticated_at(self.cookie, now),
            trusted_proxy: session.auth_mode() == SessionAuth::TrustedProxy,
            csrf_valid: session.csrf_matches(self.csrf),
            request_id,
            target: self.target,
            expiry: self.expiry,
            deadline,
        };
        (self.header, context)
    }
}

/// Host-constructed trust-boundary context passed to `/forge/v1/dispatch`
/// admission and command handlers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchContext {
    pub authenticated: bool,
    pub trusted_proxy: bool,
    pub csrf_valid: bool,
    pub request_id: String,
    pub target: Option<(String, String)>,
    pub expiry: Option<u64>,
    pub deadline: Instant,
}

/// Canonical JSON reply envelope returned over `POST /forge/v1/dispatch`.
///
/// The wire payload carries `protocol_version`, `event`, and optional `csrf`.
/// `cookie` is excluded from JSON serialization and emitted as an HTTP
/// `Set-Cookie` header when present.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DispatchReply<E> {
    pub protocol_version: u16,
    pub event: E,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csrf: Option<String>,
    #[serde(skip)]
    pub cookie: Option<String>,
}

impl<E> DispatchReply<E> {
    /// Construct a protocol-version-1 event reply without session metadata.
    pub fn event(event: E) -> Self {
        Self {
            protocol_version: CONTRACT_VERSION,
            event,
            csrf: None,
            cookie: None,
        }
    }

    /// Construct a protocol-version-1 session reply carrying a CSRF token and optional `Set-Cookie`.
    pub fn session(event: E, csrf: String, cookie: Option<String>) -> Self {
        Self {
            protocol_version: CONTRACT_VERSION,
            event,
            csrf: Some(csrf),
            cookie,
        }
    }
}

impl<E: Serialize> DispatchReply<E> {
    /// Serialize this reply into a bounded `200 OK` JSON HTTP [`Response`],
    /// attaching `Set-Cookie` when `cookie` is present.
    pub fn into_response(self, max_bytes: usize) -> Result<Response, Rejection> {
        let mut bytes = LimitedBytes::new(max_bytes);
        serde_json::to_writer(&mut bytes, &self).map_err(|_| Rejection::Limit)?;
        let mut response = Response::json(200, bytes.into_bytes());
        response.cookie = self.cookie;
        Ok(response)
    }
}

/// Parse and validate canonical `/forge/v1/dispatch` HTTP headers against `config`.
///
/// Enforces exact `Origin`, `Content-Type: application/json`, envelope and
/// contract version `1`, the closed `forge-*` header allowlist, target/expiry
/// header pairing, and unique session cookie parsing.
pub fn parse_dispatch_head<'a>(
    request: &'a Request,
    config: &DispatchConfig<'_>,
) -> Result<DispatchHead<'a>, Rejection> {
    if request.required_header("origin")? != config.origin
        || request.required_header("content-type")? != "application/json"
        || request.required_header("forge-envelope-version")? != ENVELOPE_VERSION
        || request.required_header("forge-contract-version")? != CONTRACT_VERSION_HEADER
    {
        return Err(Rejection::Invalid);
    }
    if request
        .headers
        .keys()
        .any(|k| k.starts_with("forge-") && !ALLOWED_FORGE_HEADERS.contains(&k.as_str()))
    {
        return Err(Rejection::Invalid);
    }
    let destination = request.required_header("forge-destination")?;
    let request_id = request.required_header("forge-request-id")?;
    let header = Header::new(
        RouteKey::new(destination, CONTRACT_VERSION).map_err(|_| Rejection::Invalid)?,
        request_id,
    )
    .map_err(|_| Rejection::Invalid)?;
    let (target, expiry) = if config.requires_target(destination) {
        (
            Some((
                request.required_header("forge-target-node")?.to_owned(),
                request
                    .required_header("forge-target-incarnation")?
                    .to_owned(),
            )),
            Some(request.canonical_number("forge-expires-unix-ms")?),
        )
    } else {
        if TARGET_ONLY_HEADERS
            .iter()
            .any(|k| request.headers.contains_key(*k))
        {
            return Err(Rejection::Invalid);
        }
        (None, None)
    };
    let cookie = request.cookie(config.cookie_name)?;
    let csrf = request.header(config.csrf_header);
    Ok(DispatchHead {
        header,
        cookie,
        csrf,
        target,
        expiry,
    })
}

/// Evaluate admission for the two built-in UI session routes:
///
/// - `ui.session.open`: admitted only outside trusted-proxy mode.
/// - `ui.session.resume`: admitted when authenticated or in trusted-proxy mode.
///
/// Returns `None` for non-session application destinations.
pub fn admit_session_destination(
    header: &Header,
    context: &DispatchContext,
) -> Option<Result<(), AdmissionDenied>> {
    match header.route().destination() {
        SESSION_OPEN_DESTINATION => {
            if !context.trusted_proxy {
                Some(Ok(()))
            } else {
                Some(Err(AdmissionDenied))
            }
        }
        SESSION_RESUME_DESTINATION => {
            if context.authenticated || context.trusted_proxy {
                Some(Ok(()))
            } else {
                Some(Err(AdmissionDenied))
            }
        }
        _ => None,
    }
}

/// Evaluate standard `/forge/v1/dispatch` admission: built-in UI session routes
/// plus authenticated, CSRF-verified destinations matched by
/// `allows_authenticated_destination`.
pub fn admit_with(
    header: &Header,
    context: &DispatchContext,
    allows_authenticated_destination: impl FnOnce(&str) -> bool,
) -> Result<(), AdmissionDenied> {
    if let Some(decision) = admit_session_destination(header, context) {
        return decision;
    }
    if context.authenticated
        && context.csrf_valid
        && allows_authenticated_destination(header.route().destination())
    {
        Ok(())
    } else {
        Err(AdmissionDenied)
    }
}
