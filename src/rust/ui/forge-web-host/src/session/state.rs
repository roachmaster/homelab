//! Reusable single-operator browser session lifecycle with pairing, trusted-proxy
//! rotation, constant-time cookie/CSRF verification, and CSP configuration.

use crate::http::{Rejection, Request, DEFAULT_CSP};
use serde::{Deserialize, Serialize};
use std::{
    error::Error,
    fmt,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

/// Length in ASCII hex characters of a 256-bit random session token.
pub const TOKEN_HEX_LEN: usize = 64;

/// Default `HttpOnly` session cookie name.
pub const DEFAULT_COOKIE_NAME: &str = "forge_ui";

/// Default cookie `Path` scope matching the single dispatch endpoint.
pub const DEFAULT_COOKIE_PATH: &str = "/forge/v1/dispatch";

/// Default lowercased HTTP request header name carrying the session CSRF token.
pub const DEFAULT_CSRF_HEADER: &str = "forge-csrf";

/// Default maximum failed/total pairing attempts before lockout.
pub const DEFAULT_MAX_PAIRING_ATTEMPTS: u8 = 20;

/// Default lifetime of a one-use pairing code (5 minutes).
pub const DEFAULT_PAIRING_TTL: Duration = Duration::from_secs(300);

/// Default lifetime of an active browser session (30 minutes).
pub const DEFAULT_SESSION_TTL: Duration = Duration::from_secs(1800);

/// Maximum permitted pairing code lifetime (10 minutes).
pub const MAX_PAIRING_TTL: Duration = Duration::from_secs(600);

/// Maximum permitted browser session lifetime (1 hour).
pub const MAX_SESSION_TTL: Duration = Duration::from_secs(3600);

const MAX_CSP_BYTES: usize = 4096;

/// Typed errors produced by session token generation or configuration validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// Operating-system randomness (`getrandom`) was unavailable.
    Entropy,
    /// Invalid session policy or origin configuration.
    Configuration(&'static str),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entropy => f.write_str("operating-system randomness unavailable"),
            Self::Configuration(msg) => write!(f, "invalid session configuration: {msg}"),
        }
    }
}

impl Error for SessionError {}

/// Browser session admission mode.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionAuth {
    #[default]
    Pairing,
    /// The operator trusts an access-controlled HTTPS proxy as the browser
    /// admission boundary. No request header selects or asserts this mode.
    TrustedProxy,
}

/// Outcome of a trusted-proxy session resume call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeOutcome {
    /// Existing active session was resumed without rotating credentials.
    Active,
    /// Initial session was opened for the first time without rotating the initial epoch.
    Opened,
    /// Expired session rotated cookie, CSRF token, epoch, and application body state.
    Rotated,
}

/// Pure configuration for constructing a [`Session`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    pub auth: SessionAuth,
    pub pairing_ttl: Duration,
    pub session_ttl: Duration,
    pub max_pairing_attempts: u8,
    pub secure_cookie: bool,
    pub cookie_name: String,
    pub cookie_path: String,
    pub csp: String,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self::new(
            SessionAuth::Pairing,
            DEFAULT_PAIRING_TTL,
            DEFAULT_SESSION_TTL,
            false,
        )
    }
}

impl SessionConfig {
    pub fn new(
        auth: SessionAuth,
        pairing_ttl: Duration,
        session_ttl: Duration,
        secure_cookie: bool,
    ) -> Self {
        Self {
            auth,
            pairing_ttl,
            session_ttl,
            max_pairing_attempts: DEFAULT_MAX_PAIRING_ATTEMPTS,
            secure_cookie,
            cookie_name: DEFAULT_COOKIE_NAME.to_owned(),
            cookie_path: DEFAULT_COOKIE_PATH.to_owned(),
            csp: DEFAULT_CSP.to_owned(),
        }
    }

    pub fn with_cookie_name(mut self, name: impl Into<String>) -> Self {
        self.cookie_name = name.into();
        self
    }

    pub fn with_cookie_path(mut self, path: impl Into<String>) -> Self {
        self.cookie_path = path.into();
        self
    }

    pub fn with_csp(mut self, csp: impl Into<String>) -> Self {
        self.csp = csp.into();
        self
    }

    pub fn with_max_pairing_attempts(mut self, attempts: u8) -> Self {
        self.max_pairing_attempts = attempts;
        self
    }

    /// Validate TTL bounds, cookie framing tokens, and CSP header safety.
    pub fn validate(&self) -> Result<(), SessionError> {
        if self.pairing_ttl.is_zero()
            || self.pairing_ttl > MAX_PAIRING_TTL
            || self.session_ttl.is_zero()
            || self.session_ttl > MAX_SESSION_TTL
            || self.max_pairing_attempts == 0
        {
            return Err(SessionError::Configuration("invalid limits"));
        }
        if self.cookie_name.is_empty()
            || self.cookie_name.len() > 64
            || !self
                .cookie_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(SessionError::Configuration("invalid session cookie name"));
        }
        if !self.cookie_path.starts_with('/')
            || self.cookie_path.len() > 256
            || !self
                .cookie_path
                .bytes()
                .all(|b| (33..=126).contains(&b) && b != b';')
        {
            return Err(SessionError::Configuration("invalid session cookie path"));
        }
        validate_csp(&self.csp)?;
        Ok(())
    }
}

/// Validate a Content-Security-Policy header value against header injection and empty policy.
pub fn validate_csp(csp: &str) -> Result<(), SessionError> {
    if csp.is_empty()
        || csp.len() > MAX_CSP_BYTES
        || !csp.bytes().all(|b| (32..=126).contains(&b))
    {
        return Err(SessionError::Configuration(
            "invalid content-security-policy",
        ));
    }
    Ok(())
}

/// Generate a 256-bit cryptographically random token encoded as 64 lowercase hex characters.
pub fn random_token() -> Result<String, SessionError> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|_| SessionError::Entropy)?;
    Ok(b.iter().map(|v| format!("{v:02x}")).collect())
}

/// Compare two 64-character hex tokens in constant time.
pub fn constant_time_token_eq(a: &str, b: &str) -> bool {
    a.len() == TOKEN_HEX_LEN
        && b.len() == TOKEN_HEX_LEN
        && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// Memory-only, single-operator browser session state parameterized by
/// application-specific session body `B`.
///
/// Holds the pairing challenge (in [`SessionAuth::Pairing`] mode), active cookie
/// secret, session-bound CSRF token, session epoch, CSP header policy, and the
/// caller's session-scoped state `B`.
pub struct Session<B = ()> {
    auth: SessionAuth,
    pairing: Option<String>,
    pairing_until: Instant,
    attempts: u8,
    max_attempts: u8,
    ttl: Duration,
    secure_cookie: bool,
    cookie_name: String,
    cookie_path: String,
    csp: String,
    cookie: String,
    csrf: String,
    epoch: String,
    until: Option<Instant>,
    body: B,
}

impl<B> Session<B> {
    /// Construct a new session with pre-built body state `B`.
    pub fn new(config: SessionConfig, body: B) -> Result<Self, SessionError> {
        Self::new_at(config, body, Instant::now())
    }

    /// Construct a new session anchored at an explicit clock reading `now`.
    pub fn new_at(config: SessionConfig, body: B, now: Instant) -> Result<Self, SessionError> {
        Self::try_new_at(config, now, |_| Ok::<B, SessionError>(body))
    }

    /// Construct a new session whose body `B` needs the initial session epoch.
    pub fn try_new<E>(
        config: SessionConfig,
        build_body: impl FnOnce(&str) -> Result<B, E>,
    ) -> Result<Self, E>
    where
        E: From<SessionError>,
    {
        Self::try_new_at(config, Instant::now(), build_body)
    }

    /// Construct a new session anchored at `now`, passing the initial epoch to `build_body`.
    pub fn try_new_at<E>(
        config: SessionConfig,
        now: Instant,
        build_body: impl FnOnce(&str) -> Result<B, E>,
    ) -> Result<Self, E>
    where
        E: From<SessionError>,
    {
        config.validate().map_err(E::from)?;
        let epoch = random_token().map_err(E::from)?;
        let body = build_body(&epoch)?;
        let pairing = match config.auth {
            SessionAuth::Pairing => Some(random_token().map_err(E::from)?),
            SessionAuth::TrustedProxy => None,
        };
        let cookie = random_token().map_err(E::from)?;
        let csrf = random_token().map_err(E::from)?;
        Ok(Self {
            auth: config.auth,
            pairing,
            pairing_until: now + config.pairing_ttl,
            attempts: 0,
            max_attempts: config.max_pairing_attempts,
            ttl: config.session_ttl,
            secure_cookie: config.secure_cookie,
            cookie_name: config.cookie_name,
            cookie_path: config.cookie_path,
            csp: config.csp,
            cookie,
            csrf,
            epoch,
            until: None,
            body,
        })
    }

    /// Configured browser admission mode.
    pub fn auth_mode(&self) -> SessionAuth {
        self.auth
    }

    /// Remaining one-use pairing secret, if unpaired in [`SessionAuth::Pairing`] mode.
    pub fn pairing_code(&self) -> Option<&str> {
        self.pairing.as_deref()
    }

    /// Redeem the one-use pairing code against the current clock.
    pub fn pair(&mut self, code: &str) -> bool {
        self.pair_at(code, Instant::now())
    }

    /// Redeem the one-use pairing code against an explicit clock reading `now`.
    pub fn pair_at(&mut self, code: &str, now: Instant) -> bool {
        if self.attempts >= self.max_attempts || now >= self.pairing_until {
            return false;
        }
        self.attempts += 1;
        if !self
            .pairing
            .as_ref()
            .is_some_and(|expected| constant_time_token_eq(code, expected))
        {
            return false;
        }
        self.pairing = None;
        self.until = Some(now + self.ttl);
        true
    }

    /// Return whether `cookie` matches the active, unexpired session secret.
    pub fn authenticated(&self, cookie: Option<&str>) -> bool {
        self.authenticated_at(cookie, Instant::now())
    }

    /// Return whether `cookie` matches the active session secret at `now`.
    pub fn authenticated_at(&self, cookie: Option<&str>, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
            && cookie.is_some_and(|v| constant_time_token_eq(v, &self.cookie))
    }

    /// Return whether `csrf` matches the session-bound CSRF token in constant time.
    pub fn csrf_matches(&self, csrf: Option<&str>) -> bool {
        csrf.is_some_and(|v| constant_time_token_eq(v, &self.csrf))
    }

    /// Return whether both session cookie and CSRF token are valid for the active session.
    pub fn authorized(&self, cookie: Option<&str>, csrf: Option<&str>) -> bool {
        self.authorized_at(cookie, csrf, Instant::now())
    }

    /// Return whether both session cookie and CSRF token are valid at `now`.
    pub fn authorized_at(&self, cookie: Option<&str>, csrf: Option<&str>, now: Instant) -> bool {
        self.authenticated_at(cookie, now) && self.csrf_matches(csrf)
    }

    /// Extract this session's configured cookie from an HTTP [`Request`].
    pub fn request_cookie<'a>(&self, req: &'a Request) -> Result<Option<&'a str>, Rejection> {
        req.cookie(&self.cookie_name)
    }

    /// Verify both session cookie and `Forge-CSRF` header from an HTTP [`Request`].
    pub fn request_authorized(&self, req: &Request) -> Result<bool, Rejection> {
        self.request_authorized_at(req, Instant::now())
    }

    /// Verify both session cookie and `Forge-CSRF` header from an HTTP [`Request`] at `now`.
    pub fn request_authorized_at(&self, req: &Request, now: Instant) -> Result<bool, Rejection> {
        let cookie = self.request_cookie(req)?;
        let csrf = req.header(DEFAULT_CSRF_HEADER);
        Ok(self.authorized_at(cookie, csrf, now))
    }

    /// Called only after configured proxy-mode admission. A second browser gets
    /// the same active single-operator session; it does not invalidate the first.
    /// An expired session rotates all credentials before invoking `on_rotate`
    /// with `(&mut B, new_epoch)`.
    pub fn resume_proxy_with(
        &mut self,
        on_rotate: impl FnOnce(&mut B, &str),
    ) -> Result<ResumeOutcome, SessionError> {
        self.resume_proxy_at_with(Instant::now(), on_rotate)
    }

    /// Like [`Self::resume_proxy_with`] using an explicit clock reading `now`.
    pub fn resume_proxy_at_with(
        &mut self,
        now: Instant,
        on_rotate: impl FnOnce(&mut B, &str),
    ) -> Result<ResumeOutcome, SessionError> {
        if self.until.is_some_and(|until| now < until) {
            return Ok(ResumeOutcome::Active);
        }
        let outcome = if self.until.is_some() {
            let cookie = random_token()?;
            let csrf = random_token()?;
            let epoch = random_token()?;
            self.cookie = cookie;
            self.csrf = csrf;
            self.epoch = epoch;
            on_rotate(&mut self.body, &self.epoch);
            ResumeOutcome::Rotated
        } else {
            ResumeOutcome::Opened
        };
        self.until = Some(now + self.ttl);
        Ok(outcome)
    }

    /// Current session-bound CSRF token.
    pub fn csrf(&self) -> &str {
        &self.csrf
    }

    /// Current session epoch identifier.
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    /// Configured Content-Security-Policy header value.
    pub fn csp(&self) -> &str {
        &self.csp
    }

    /// Configured cookie name (default: `"forge_ui"`).
    pub fn cookie_name(&self) -> &str {
        &self.cookie_name
    }

    /// Configured cookie `Path` scope (default: `"/forge/v1/dispatch"`).
    pub fn cookie_path(&self) -> &str {
        &self.cookie_path
    }

    /// Format the `Set-Cookie` header value with `HttpOnly`, `SameSite=Strict`,
    /// scoped `Path`, bounded `Max-Age`, and optional `Secure`.
    pub fn cookie_header(&self) -> String {
        format!(
            "{}={}; HttpOnly; SameSite=Strict; Path={}; Max-Age={}{}",
            self.cookie_name,
            self.cookie,
            self.cookie_path,
            self.ttl.as_secs().max(1),
            if self.secure_cookie { "; Secure" } else { "" }
        )
    }

    /// Borrow the application-specific session body.
    pub fn body(&self) -> &B {
        &self.body
    }

    /// Mutably borrow the application-specific session body.
    pub fn body_mut(&mut self) -> &mut B {
        &mut self.body
    }
}

impl<B: Default> Session<B> {
    /// Resume or open a trusted-proxy session, resetting `B` to `B::default()` on rotation.
    pub fn resume_proxy(&mut self) -> Result<ResumeOutcome, SessionError> {
        self.resume_proxy_with(|body, _| *body = B::default())
    }

    /// Like [`Self::resume_proxy`] using an explicit clock reading `now`.
    pub fn resume_proxy_at(&mut self, now: Instant) -> Result<ResumeOutcome, SessionError> {
        self.resume_proxy_at_with(now, |body, _| *body = B::default())
    }
}
