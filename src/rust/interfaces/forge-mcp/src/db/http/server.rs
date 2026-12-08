//! The HTTP transport (Handler + Server in mcp_server.py):
//! thread-per-connection HTTP/1.1 with keep-alive, Python's
//! consume-request-body alignment discipline, host/origin
//! admission, bearer authentication with the failure limiter,
//! and the route table. OAuth routes arrive with the OAuth
//! module.

use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::db::app::{error_response, McpApp, MCP_PATH, PRESENCE_PATH, PROTOCOL_VERSIONS};
use crate::db::auth::{header_get, header_get_all, Principal};
use crate::db::dispatch_wire;

pub(super) type BodyResult = (Option<Vec<u8>>, Option<&'static str>);

pub fn serve(listener: TcpListener, app: Arc<McpApp>) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let app = Arc::clone(&app);
                std::thread::spawn(move || handle_connection(stream, app));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

pub(super) struct Conn {
    pub(super) reader: BufReader<TcpStream>,
    writer: TcpStream,
    pub(super) app: Arc<McpApp>,
    peer: SocketAddr,
    local_port: u16,
    pub(super) method: String,
    pub(super) path: String,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body_cache: Option<BodyResult>,
    pub(super) close_connection: bool,
}

/// Serve a single accepted connection using the same routes as the listener.
pub fn handle_connection(stream: TcpStream, app: Arc<McpApp>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let peer = stream
        .peer_addr()
        .unwrap_or(SocketAddr::from(([127, 0, 0, 1], 0)));
    let local_port = stream.local_addr().map(|addr| addr.port()).unwrap_or(0);
    let mut conn = Conn {
        reader: BufReader::new(stream),
        writer,
        app,
        peer,
        local_port,
        method: String::new(),
        path: String::new(),
        headers: Vec::new(),
        body_cache: None,
        close_connection: false,
    };
    loop {
        conn.body_cache = None;
        conn.close_connection = false;
        if !conn.read_request() {
            return;
        }
        conn.dispatch();
        if conn.close_connection {
            return;
        }
    }
}

impl Conn {
    pub(super) fn send_json(
        &mut self,
        status: u16,
        body: Option<&Value>,
        extra: &[(&str, String)],
    ) {
        self.consume_body();
        let data = body
            .map(|value| serde_json::to_string(value).unwrap_or_default())
            .unwrap_or_default();
        let mut headers: Vec<(String, String)> = Vec::new();
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        headers.push(("Content-Length".into(), data.len().to_string()));
        headers.push(("Cache-Control".into(), "no-store".into()));
        headers.push(("X-Content-Type-Options".into(), "nosniff".into()));
        for (key, value) in extra {
            if key.eq_ignore_ascii_case("connection") && value.eq_ignore_ascii_case("close") {
                self.close_connection = true;
            }
            headers.push((key.to_string(), value.clone()));
        }
        if self.close_connection
            && !headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case("connection"))
        {
            headers.push(("Connection".into(), "close".into()));
        }
        self.write_response(status, &headers, data.as_bytes());
    }

    pub(super) fn write_response(
        &mut self,
        status: u16,
        headers: &[(String, String)],
        data: &[u8],
    ) {
        let reason = reason_phrase(status);
        let mut out = format!("HTTP/1.1 {status} {reason}\r\nServer: homelab-mcp\r\n");
        for (key, value) in headers {
            out.push_str(&format!("{key}: {value}\r\n"));
        }
        out.push_str("\r\n");
        let _ = self.writer.write_all(out.as_bytes());
        if self.method != "HEAD" {
            let _ = self.writer.write_all(data);
        }
        let _ = self.writer.flush();
    }

    pub(super) fn client_key(&self) -> String {
        let peer = self.peer.ip();
        if self.app.config.trust_cf_connecting_ip && peer.is_loopback() {
            if let Some(forwarded) = header_get(&self.headers, "CF-Connecting-IP") {
                if let Ok(address) = forwarded.trim().parse::<std::net::IpAddr>() {
                    return address.to_string();
                }
            }
        }
        peer.to_string()
    }

    /// admit(): host/origin checks shared by every route.
    pub(super) fn admit(&mut self) -> bool {
        let host = header_get(&self.headers, "Host")
            .unwrap_or_default()
            .to_lowercase();
        if !self.app.config.allowed_hosts.contains(&host) {
            let status = if host.is_empty() { 400 } else { 421 };
            self.send_json(
                status,
                Some(&json!({"error": "invalid_host"})),
                &[("Connection", "close".to_string())],
            );
            return false;
        }
        if let Some(origin) = header_get(&self.headers, "Origin") {
            let mut allowed = self.app.config.allowed_origins.clone();
            if let Some(oauth) = &self.app.oauth {
                if self.path.starts_with("/oauth/") {
                    allowed.insert(oauth.issuer.to_lowercase());
                }
            }
            if !allowed.contains(origin.to_lowercase().trim_end_matches('/')) {
                self.send_json(
                    403,
                    Some(&json!({"error": "origin_not_allowed"})),
                    &[("Connection", "close".to_string())],
                );
                return false;
            }
        }
        true
    }

    pub(super) fn authenticate(&mut self) -> Option<Principal> {
        let key = self.client_key();
        let wait = self.app.limiter.retry_after(&key);
        if wait > 0 {
            self.send_json(
                429,
                Some(&json!({"error": "too_many_failed_attempts"})),
                &[
                    ("Retry-After", wait.to_string()),
                    ("Connection", "close".to_string()),
                ],
            );
            return None;
        }
        let principal = self.app.auth.authenticate(&self.headers);
        let Some(principal) = principal else {
            self.app.limiter.record_failure(&key);
            let presented = header_get(&self.headers, "Authorization").is_some();
            let mut challenge = "Bearer realm=\"homelab-mcp\"".to_string();
            if let Some(oauth) = &self.app.oauth {
                challenge += &format!(", resource_metadata=\"{}\"", oauth.resource_metadata_url());
            }
            if presented {
                challenge += ", error=\"invalid_token\"";
            }
            eprintln!("auth failure key={key} presented={presented}");
            self.send_json(
                401,
                Some(&json!({"error": if presented { "invalid_token" } else { "missing_token" }})),
                &[("WWW-Authenticate", challenge)],
            );
            return None;
        };
        self.app.limiter.record_success(&key);
        Some(principal)
    }

    fn presence_read(&mut self) {
        let local = self.peer.ip().is_loopback();
        let hosts = header_get_all(&self.headers, "Host");
        let allowed: Vec<String> = ["localhost", "127.0.0.1", "[::1]"]
            .iter()
            .flat_map(|host| [host.to_string(), format!("{host}:{}", self.local_port)])
            .collect();
        if !local
            || hosts.len() != 1
            || !allowed.contains(&hosts[0].to_lowercase())
            || header_get(&self.headers, "CF-Connecting-IP").is_some()
            || header_get(&self.headers, "Origin").is_some()
        {
            self.send_json(
                403,
                Some(&json!({"error": "local_reader_required"})),
                &[("Connection", "close".to_string())],
            );
            return;
        }
        if self.path != PRESENCE_PATH {
            self.send_json(400, Some(&json!({"error": "unexpected_query"})), &[]);
            return;
        }
        let Some(presence) = &self.app.presence else {
            self.send_json(503, Some(&json!({"error": "presence_unavailable"})), &[]);
            return;
        };
        let key = format!("presence-reader:{}", self.peer.ip());
        let wait = self.app.limiter.retry_after(&key);
        if wait > 0 {
            self.send_json(
                429,
                Some(&json!({"error": "too_many_failed_attempts"})),
                &[("Retry-After", wait.to_string())],
            );
            return;
        }
        if !presence.reader.authenticate(&self.headers) {
            self.app.limiter.record_failure(&key);
            self.send_json(401, Some(&json!({"error": "invalid_reader_token"})), &[]);
            return;
        }
        self.app.limiter.record_success(&key);
        match presence.snapshot() {
            Ok(result) => self.send_json(200, Some(&result), &[]),
            Err(_) => self.send_json(503, Some(&json!({"error": "presence_unavailable"})), &[]),
        }
    }

    pub(super) fn admit_origin(&mut self) -> bool {
        if self.app.config.access.as_ref().is_some_and(|policy| {
            policy
                .admit(
                    header_get_all(&self.headers, forge_clients::access::ASSERTION_HEADER)
                        .into_iter(),
                )
                .is_none()
        }) {
            self.close_connection = true;
            self.body_cache = Some((None, Some("denied")));
            self.send_json(
                403,
                Some(&json!({"error":"ingress_identity_required"})),
                &[],
            );
            return false;
        }
        true
    }

    fn dispatch(&mut self) {
        if self.path == dispatch_wire::PATH
            || (self.method == "GET"
                && self
                    .path
                    .split_once('?')
                    .is_some_and(|(path, _)| path == dispatch_wire::PATH))
        {
            self.forge_dispatch();
            return;
        }
        // Presence authenticates its loopback reader separately. Health returns a status only.
        let internal_presence =
            self.method == "GET" && self.path.split('?').next() == Some(PRESENCE_PATH);
        let health = self.method == "GET" && self.path == "/healthz";
        if !internal_presence && !health && !self.admit_origin() {
            return;
        }
        match self.method.as_str() {
            "GET" => self.do_get(),
            "POST" => self.do_post(),
            "DELETE" => {
                if self.admit() && self.authenticate().is_some() {
                    self.send_json(
                        405,
                        Some(&json!({"error": "method_not_allowed"})),
                        &[("Allow", "POST".to_string())],
                    );
                }
            }
            _ => {
                self.close_connection = true;
                self.send_json(501, Some(&json!({"error": "not_implemented"})), &[]);
            }
        }
    }

    fn do_get(&mut self) {
        if self.path.split('?').next().unwrap_or_default() == PRESENCE_PATH {
            self.presence_read();
            return;
        }
        if !self.admit() {
            return;
        }
        let route = self.path.split('?').next().unwrap_or_default().to_string();
        if self.path == "/healthz" {
            self.send_json(200, Some(&json!({"status": "ok"})), &[]);
        } else if self.app.oauth.is_some()
            && (route == "/.well-known/oauth-protected-resource"
                || route == "/.well-known/oauth-protected-resource/mcp")
        {
            let metadata = self
                .app
                .oauth
                .as_ref()
                .unwrap()
                .protected_resource_metadata();
            self.send_json(
                200,
                Some(&metadata),
                &[("Cache-Control", "max-age=300".to_string())],
            );
        } else if self.app.oauth.is_some() && route == "/.well-known/oauth-authorization-server" {
            let metadata = self
                .app
                .oauth
                .as_ref()
                .unwrap()
                .authorization_server_metadata();
            self.send_json(
                200,
                Some(&metadata),
                &[("Cache-Control", "max-age=300".to_string())],
            );
        } else if self.app.oauth.is_some() && route == "/oauth/authorize" {
            self.oauth_authorize_get();
        } else if route == MCP_PATH {
            if self.authenticate().is_some() {
                self.send_json(
                    405,
                    Some(&json!({"error": "method_not_allowed"})),
                    &[("Allow", "POST".to_string())],
                );
            }
        } else {
            self.send_json(404, Some(&json!({"error": "not_found"})), &[]);
        }
    }

    fn do_post(&mut self) {
        if !self.admit() {
            return;
        }
        let route = self.path.split('?').next().unwrap_or_default().to_string();
        if self.app.oauth.is_some()
            && (route == "/oauth/token" || route == "/oauth/revoke" || route == "/oauth/authorize")
        {
            self.oauth_post(&route);
            return;
        }
        if route != MCP_PATH {
            self.send_json(404, Some(&json!({"error": "not_found"})), &[]);
            return;
        }
        let Some(principal) = self.authenticate() else {
            return;
        };
        if let Some(version) = header_get(&self.headers, "MCP-Protocol-Version") {
            if !PROTOCOL_VERSIONS.contains(&version) {
                let body = error_response(
                    Value::Null,
                    -32600,
                    &format!("Unsupported MCP-Protocol-Version {version}"),
                );
                self.send_json(400, Some(&body), &[]);
                return;
            }
        }
        let content_type = header_get(&self.headers, "Content-Type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        if content_type != "application/json" {
            let body = error_response(Value::Null, -32700, "Content-Type must be application/json");
            self.send_json(415, Some(&body), &[]);
            return;
        }
        let (body, reason) = self.consume_body();
        let Some(body) = body else {
            if reason == Some("too_large") {
                let body = error_response(Value::Null, -32700, "request too large");
                self.send_json(413, Some(&body), &[("Connection", "close".to_string())]);
            } else {
                let body = error_response(Value::Null, -32700, "Content-Length required");
                self.send_json(411, Some(&body), &[("Connection", "close".to_string())]);
            }
            return;
        };
        let message: Value = match serde_json::from_slice(&body) {
            Ok(message) => message,
            Err(_) => {
                let body = error_response(Value::Null, -32700, "Parse error");
                self.send_json(400, Some(&body), &[]);
                return;
            }
        };
        if message.is_array() {
            let body = error_response(Value::Null, -32600, "JSON-RPC batches are not supported");
            self.send_json(400, Some(&body), &[]);
            return;
        }
        if message.is_object()
            && !message.as_object().unwrap().contains_key("method")
            && (message.get("result").is_some() || message.get("error").is_some())
        {
            self.send_json(202, None, &[]);
            return;
        }
        match self.app.handle_rpc(&message, &principal) {
            None => self.send_json(202, None, &[]),
            Some(response) => self.send_json(200, Some(&response), &[]),
        }
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        421 => "Misdirected Request",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Response",
    }
}
