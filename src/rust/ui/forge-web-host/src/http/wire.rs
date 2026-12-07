//! Bounded HTTP/1.1 wire parsing, request/response framing, and Access admission.

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    net::TcpStream,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// Maximum HTTP/1.1 request header block accepted on loopback ingress.
pub const MAX_HEADER_BYTES: usize = 16_384;

/// Default strict Content-Security-Policy applied to every loopback response.
pub const DEFAULT_CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; worker-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'none'";

/// Reserved path prefixes excluded from stale-document navigation fallback redirects.
pub const RESERVED_PREFIXES: &[&str] = &["/forge/v1", "/api", "/cdn-cgi"];

/// Canonical HTTP/1.1 reason phrase for bounded web-host status codes.
pub fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        _ => "Service Unavailable",
    }
}

/// Bounded HTTP request rejection categories mapped to fixed status codes and JSON labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    Invalid,
    Denied,
    Limit,
    Unavailable,
}

impl Rejection {
    pub fn status(self) -> u16 {
        match self {
            Self::Invalid => 400,
            Self::Denied => 401,
            Self::Limit => 413,
            Self::Unavailable => 503,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Invalid => "invalid_request",
            Self::Denied => "denied",
            Self::Limit => "limit",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Parsed HTTP/1.1 request with lowercased unique headers and bounded body bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Request {
    /// Lookup a lowercased header value.
    pub fn header(&self, key: &str) -> Option<&str> {
        self.headers.get(key).map(String::as_str)
    }

    /// Require a non-empty header value of at most 256 bytes.
    pub fn required_header(&self, key: &str) -> Result<&str, Rejection> {
        self.header(key)
            .filter(|v| !v.is_empty() && v.len() <= 256)
            .ok_or(Rejection::Invalid)
    }

    /// Extract a unique named cookie from the `Cookie` header, rejecting malformed or duplicate entries.
    pub fn cookie(&self, cookie_name: &str) -> Result<Option<&str>, Rejection> {
        let Some(value) = self.header("cookie") else {
            return Ok(None);
        };
        let mut found = None;
        for part in value.split(';') {
            let (name, value) = part.trim().split_once('=').ok_or(Rejection::Invalid)?;
            if name == cookie_name && found.replace(value).is_some() {
                return Err(Rejection::Invalid);
            }
        }
        Ok(found)
    }

    /// Parse a required header as a canonical unsigned decimal integer (no leading zeros).
    pub fn canonical_number(&self, key: &str) -> Result<u64, Rejection> {
        let v = self.required_header(key)?;
        if !v.bytes().all(|c| c.is_ascii_digit()) || (v.len() > 1 && v.starts_with('0')) {
            return Err(Rejection::Invalid);
        }
        v.parse().map_err(|_| Rejection::Invalid)
    }

    /// Exact local role probe (`GET /healthz`). It returns no asset, session or application data.
    pub fn is_readiness(&self) -> bool {
        self.method == "GET" && self.path == "/healthz"
    }

    /// Detect top-level browser HTML document navigations to unknown non-reserved paths.
    pub fn is_stale_document_navigation(&self, reserved_prefixes: &[&str]) -> bool {
        fn accepts_html(accept: &str) -> bool {
            accept.split(',').any(|range| {
                let mut parts = range.split(';');
                parts
                    .next()
                    .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/html"))
                    && parts
                        .filter_map(|part| part.split_once('='))
                        .find(|(name, _)| name.trim().eq_ignore_ascii_case("q"))
                        .is_none_or(|(_, quality)| {
                            quality
                                .trim()
                                .parse::<f32>()
                                .is_ok_and(|quality| quality > 0.0 && quality <= 1.0)
                        })
            })
        }

        let path = self
            .path
            .split_once('?')
            .map_or(self.path.as_str(), |(path, _)| path);
        let reserved = reserved_prefixes.iter().any(|prefix| {
            path == *prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|tail| tail.starts_with('/'))
        });
        // Accept covers browsers that omit Fetch Metadata. When present, metadata
        // excludes frames, asset requests and fetches even if they request HTML.
        matches!(self.method.as_str(), "GET" | "HEAD")
            && path.starts_with('/')
            && !path.starts_with("//")
            && !reserved
            && self
                .header("sec-fetch-mode")
                .is_none_or(|value| value == "navigate")
            && self
                .header("sec-fetch-dest")
                .is_none_or(|value| value == "document")
            && self.header("accept").is_some_and(accepts_html)
    }
}

/// Request head parsed off a TCP stream together with its declared `Content-Length`.
#[derive(Debug)]
pub struct Incoming {
    pub request: Request,
    pub length: usize,
}

/// Bounded HTTP/1.1 response written with `Connection: close` and strict security headers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub mime: &'static str,
    pub body: Vec<u8>,
    pub cookie: Option<String>,
    pub allow: Option<&'static str>,
    pub location: Option<&'static str>,
    pub head: bool,
}

impl Response {
    pub fn ok(mime: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            mime,
            body,
            cookie: None,
            allow: None,
            location: None,
            head: false,
        }
    }

    pub fn json(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            mime: "application/json",
            body,
            cookie: None,
            allow: None,
            location: None,
            head: false,
        }
    }

    pub fn error(status: u16, label: &str) -> Self {
        Self {
            status,
            mime: "application/json",
            body: format!("{{\"error\":\"{label}\"}}").into_bytes(),
            cookie: None,
            allow: None,
            location: None,
            head: false,
        }
    }

    pub fn rejected(e: Rejection) -> Self {
        Self::error(e.status(), e.label())
    }

    pub fn method_not_allowed(allow: &'static str) -> Self {
        let mut response = Self::error(405, "method_not_allowed");
        response.allow = Some(allow);
        response
    }

    pub fn post_required() -> Self {
        Self::method_not_allowed("POST")
    }

    pub fn redirect(location: &'static str, head: bool) -> Self {
        Self {
            status: 302,
            mime: "text/html; charset=utf-8",
            body: Vec::new(),
            cookie: None,
            allow: None,
            location: Some(location),
            head,
        }
    }

    pub fn readiness_ok() -> Self {
        Self::json(200, br#"{"status":"ok"}"#.to_vec())
    }
}

/// Bounded `std::io::Write` sink for serializing capped HTTP response payloads.
#[derive(Debug, Default)]
pub struct LimitedBytes {
    bytes: Vec<u8>,
    max: usize,
}

impl LimitedBytes {
    pub fn new(max: usize) -> Self {
        Self {
            bytes: Vec::new(),
            max,
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl Write for LimitedBytes {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if b.len() > self.max.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("response limit"));
        }
        self.bytes.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Compute remaining time before `deadline`, failing with `TimedOut` once elapsed.
pub fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "request deadline"))
}

fn read_chunk(
    s: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<usize, Rejection> {
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(Rejection::Unavailable);
        }
        let left = remaining(deadline).map_err(|_| Rejection::Unavailable)?;
        s.set_read_timeout(Some(left.min(Duration::from_millis(100))))
            .map_err(|_| Rejection::Unavailable)?;
        match s.read(buf) {
            Ok(n) => return Ok(n),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => return Err(Rejection::Invalid),
        }
    }
}

/// Read at most one bounded HTTP/1.1 header block and retain any body bytes already received.
pub fn read_head(
    s: &mut TcpStream,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<Incoming, Rejection> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 2048];
    let (end, method, path, headers) = loop {
        let mut fields = [httparse::EMPTY_HEADER; 48];
        let mut parsed = httparse::Request::new(&mut fields);
        match parsed.parse(&raw).map_err(|_| Rejection::Invalid)? {
            httparse::Status::Complete(end) => {
                if end > MAX_HEADER_BYTES || parsed.version != Some(1) {
                    return Err(Rejection::Invalid);
                }
                let mut headers = BTreeMap::new();
                for field in parsed.headers.iter() {
                    let name = field.name.to_ascii_lowercase();
                    let value = std::str::from_utf8(field.value).map_err(|_| Rejection::Invalid)?;
                    if !value.bytes().all(|b| (32..=126).contains(&b))
                        || headers.insert(name, value.trim().to_owned()).is_some()
                    {
                        return Err(Rejection::Invalid);
                    }
                }
                break (
                    end,
                    parsed.method.ok_or(Rejection::Invalid)?.to_owned(),
                    parsed.path.ok_or(Rejection::Invalid)?.to_owned(),
                    headers,
                );
            }
            httparse::Status::Partial => {
                if raw.len() >= MAX_HEADER_BYTES {
                    return Err(Rejection::Limit);
                }
                let n = read_chunk(s, &mut chunk, deadline, stop)?;
                if n == 0 {
                    return Err(Rejection::Invalid);
                }
                raw.extend_from_slice(&chunk[..n]);
            }
        }
    };
    if headers.contains_key("transfer-encoding")
        || headers.contains_key("upgrade")
        || headers.contains_key("expect")
        || headers
            .get("connection")
            .is_some_and(|v| v.to_ascii_lowercase().contains("upgrade"))
    {
        return Err(Rejection::Invalid);
    }
    let length = match headers.get("content-length") {
        None => 0,
        Some(v) => {
            if v.is_empty()
                || !v.bytes().all(|c| c.is_ascii_digit())
                || (v.len() > 1 && v.starts_with('0'))
            {
                return Err(Rejection::Invalid);
            }
            v.parse::<usize>().map_err(|_| Rejection::Limit)?
        }
    };
    let body = raw.split_off(end);
    if body.len() > length {
        return Err(Rejection::Invalid);
    }
    Ok(Incoming {
        request: Request {
            method,
            path,
            headers,
            body,
        },
        length,
    })
}

/// Read the remaining body bytes of an `Incoming` request up to `max_body`.
pub fn complete_request(
    s: &mut TcpStream,
    incoming: Incoming,
    max_body: usize,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<Request, Rejection> {
    let Incoming {
        mut request,
        length,
    } = incoming;
    let mut chunk = [0u8; 2048];
    if length > max_body {
        return Err(Rejection::Limit);
    }
    while request.body.len() < length {
        let cap = (length - request.body.len()).min(chunk.len());
        let n = read_chunk(s, &mut chunk[..cap], deadline, stop)?;
        if n == 0 {
            return Err(Rejection::Invalid);
        }
        request.body.extend_from_slice(&chunk[..n]);
    }
    Ok(request)
}

/// Verify optional Cloudflare Access browser admission; local `/healthz` probes bypass Access.
pub fn browser_admitted(
    policy: Option<&forge_clients::access::AccessVerifier>,
    req: &Request,
) -> bool {
    if req.is_readiness() {
        return true;
    }
    policy.is_none_or(|policy| {
        policy.admits_operator(
            req.headers
                .get(forge_clients::access::ASSERTION_HEADER)
                .map(String::as_str)
                .into_iter(),
        )
    })
}

/// Write a bounded HTTP/1.1 response with [`DEFAULT_CSP`] and strict security headers.
pub fn write_response(s: &mut TcpStream, r: Response, deadline: Instant) -> io::Result<()> {
    write_response_with_csp(s, r, DEFAULT_CSP, deadline)
}

/// Write a bounded HTTP/1.1 response with an explicit Content-Security-Policy header value.
pub fn write_response_with_csp(
    s: &mut TcpStream,
    r: Response,
    csp: &str,
    deadline: Instant,
) -> io::Result<()> {
    s.set_write_timeout(Some(remaining(deadline)?))?;
    let reason = status_reason(r.status);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: {}\r\n",
        r.status,
        reason,
        r.body.len(),
        r.mime,
        csp,
    );
    if let Some(c) = r.cookie {
        head.push_str(&format!("Set-Cookie: {c}\r\n"));
    }
    if let Some(a) = r.allow {
        head.push_str(&format!("Allow: {a}\r\n"));
    }
    if let Some(location) = r.location {
        head.push_str(&format!("Location: {location}\r\n"));
    }
    head.push_str("\r\n");
    write_bounded(s, head.as_bytes(), deadline)?;
    if !r.head {
        write_bounded(s, &r.body, deadline)?;
    }
    Ok(())
}

fn write_bounded(s: &mut TcpStream, mut b: &[u8], deadline: Instant) -> io::Result<()> {
    while !b.is_empty() {
        s.set_write_timeout(Some(remaining(deadline)?))?;
        let n = s.write(b)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "failed to write response bytes",
            ));
        }
        b = &b[n..];
    }
    Ok(())
}
