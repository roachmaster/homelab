//! Synchronous bounded HTTP/1.1 webhook ingress server (`POST /webhooks/github`,
//! `GET /healthz`, `GET /readyz`) delegating inward exclusively through
//! `POST /forge/v1/dispatch`.

use forge_core::io_client::IoClient;
use forge_work::github_ingress::{
    FrontDoorRequest, FrontDoorResponse, GitHubIngestError, GitHubWebhookAdapter,
    WebhookDisposition, GITHUB_DELIVERY_HEADER, GITHUB_EVENT_HEADER, MAX_GITHUB_WEBHOOK_BYTES,
    SIGNATURE_HEADER,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const WEBHOOK_PATH: &str = "/webhooks/github";
const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_SLOTS: usize = 24;
const SOCKET_TIMEOUT_SECS: u64 = 5;
const ACCEPT_POLL_MS: u64 = 50;

type Headers = Vec<(String, String)>;

/// Production `ureq` client forwarding `git.github.event.ingest@1` frames to
/// `POST /forge/v1/dispatch`.
pub struct UreqFrontDoorClient {
    base_url: String,
    agent: ureq::Agent,
}

impl UreqFrontDoorClient {
    pub fn new(base_url: String, timeout: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .build()
            .into();
        Self { base_url, agent }
    }
}

impl IoClient for UreqFrontDoorClient {
    type Request = FrontDoorRequest;
    type Response = FrontDoorResponse;
    type Error = String;

    fn execute(&self, request: FrontDoorRequest) -> Result<FrontDoorResponse, String> {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), request.path);
        let mut req = self.agent.post(&url);
        for (name, value) in &request.headers {
            req = req.header(name.as_str(), value.as_str());
        }
        let mut response = req
            .send(request.body.as_slice())
            .map_err(|e| format!("front door dispatch failed: {e}"))?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_vec()
            .map_err(|e| format!("front door response read failed: {e}"))?;
        Ok(FrontDoorResponse { status, body })
    }
}

/// Bounded HTTP/1.1 listener wrapping [`GitHubWebhookAdapter`].
pub struct GitHubIngressHttpServer<D> {
    listener: TcpListener,
    addr: SocketAddr,
    adapter: Arc<GitHubWebhookAdapter<D>>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl<D> GitHubIngressHttpServer<D>
where
    D: IoClient<Request = FrontDoorRequest, Response = FrontDoorResponse, Error = String>
        + Send
        + Sync
        + 'static,
{
    pub fn bind(
        bind_addr: SocketAddr,
        adapter: Arc<GitHubWebhookAdapter<D>>,
    ) -> Result<Self, String> {
        let listener =
            TcpListener::bind(bind_addr).map_err(|e| format!("bind {bind_addr}: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?;
        Ok(Self {
            listener,
            addr,
            adapter,
            ready: Arc::new(AtomicBool::new(true)),
            stop: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn ready_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.ready)
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub fn shutdown(&self) {
        self.ready.store(false, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn serve_until_shutdown(&self) {
        let slots = Arc::new(AtomicUsize::new(0));
        while !self.stop.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if slots.load(Ordering::SeqCst) >= MAX_SLOTS {
                        drop(stream);
                        continue;
                    }
                    slots.fetch_add(1, Ordering::SeqCst);
                    let slots = Arc::clone(&slots);
                    let adapter = Arc::clone(&self.adapter);
                    let ready = self.ready.load(Ordering::SeqCst);
                    std::thread::spawn(move || {
                        handle_connection(stream, adapter.as_ref(), ready);
                        slots.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(ACCEPT_POLL_MS));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(ACCEPT_POLL_MS)),
            }
        }
    }
}

enum ParsedHttp {
    Ready {
        method: String,
        path: String,
        headers: Headers,
        body: Vec<u8>,
    },
    EarlyError {
        status: u16,
        code: &'static str,
        allow: Option<&'static str>,
    },
}

fn handle_connection<D>(mut stream: TcpStream, adapter: &GitHubWebhookAdapter<D>, ready: bool)
where
    D: IoClient<Request = FrontDoorRequest, Response = FrontDoorResponse, Error = String>,
{
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(SOCKET_TIMEOUT_SECS)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(SOCKET_TIMEOUT_SECS)));

    let Some(parsed) = read_http(&mut stream) else {
        return;
    };
    let (method, path, headers, body) = match parsed {
        ParsedHttp::Ready {
            method,
            path,
            headers,
            body,
        } => (method, path, headers, body),
        ParsedHttp::EarlyError {
            status,
            code,
            allow,
        } => {
            respond_json(&mut stream, status, &json!({ "error": code }), allow);
            return;
        }
    };

    if path == "/healthz" {
        if method != "GET" {
            respond_json(
                &mut stream,
                405,
                &json!({ "error": "method_not_allowed" }),
                Some("GET"),
            );
            return;
        }
        respond_json(
            &mut stream,
            200,
            &json!({ "status": "alive", "service": "forge-github-ingress" }),
            None,
        );
        return;
    }

    if path == "/readyz" {
        if method != "GET" {
            respond_json(
                &mut stream,
                405,
                &json!({ "error": "method_not_allowed" }),
                Some("GET"),
            );
            return;
        }
        let (code, label) = if ready {
            (200, "ready")
        } else {
            (503, "not_ready")
        };
        respond_json(
            &mut stream,
            code,
            &json!({ "status": label, "service": "forge-github-ingress" }),
            None,
        );
        return;
    }

    if path != WEBHOOK_PATH {
        respond_json(&mut stream, 404, &json!({ "error": "not_found" }), None);
        return;
    }
    if method != "POST" {
        respond_json(
            &mut stream,
            405,
            &json!({ "error": "method_not_allowed" }),
            Some("POST"),
        );
        return;
    }

    let content_types = header_values(&headers, "Content-Type");
    let json_ct = content_types.len() == 1
        && content_types[0]
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json");
    if !json_ct {
        respond_json(&mut stream, 415, &json!({ "error": "json_required" }), None);
        return;
    }

    let sig = match single_header(&headers, SIGNATURE_HEADER) {
        Ok(v) => v,
        Err(()) => {
            respond_json(
                &mut stream,
                403,
                &json!({ "error": "invalid_signature" }),
                None,
            );
            return;
        }
    };
    let delivery = match single_header(&headers, GITHUB_DELIVERY_HEADER) {
        Ok(v) => v,
        Err(()) => {
            respond_json(
                &mut stream,
                400,
                &json!({ "error": "invalid_request" }),
                None,
            );
            return;
        }
    };
    let event = match single_header(&headers, GITHUB_EVENT_HEADER) {
        Ok(v) => v,
        Err(()) => {
            respond_json(
                &mut stream,
                400,
                &json!({ "error": "invalid_request" }),
                None,
            );
            return;
        }
    };

    match adapter.handle_webhook(&body, sig, delivery, event) {
        Ok(WebhookDisposition::Ignored { .. }) => respond_empty(&mut stream, 204),
        Ok(WebhookDisposition::Forwarded {
            request_id,
            delivery_id,
            ref_name,
            after_oid,
            ..
        }) => respond_json(
            &mut stream,
            202,
            &json!({
                "status": "accepted",
                "request_id": request_id,
                "delivery_id": delivery_id,
                "ref_name": ref_name,
                "after_oid": after_oid,
            }),
            None,
        ),
        Err(GitHubIngestError::Rejected { status, code, .. }) => {
            respond_json(&mut stream, status, &json!({ "error": code }), None);
        }
        Err(GitHubIngestError::Unavailable(_)) => {
            respond_json(&mut stream, 503, &json!({ "error": "unavailable" }), None);
        }
    }
}

fn read_http(stream: &mut TcpStream) -> Option<ParsedHttp> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buffer.len() > MAX_HEADER_BYTES {
            return Some(ParsedHttp::EarlyError {
                status: 400,
                code: "headers_too_large",
                allow: None,
            });
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    };

    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split(' ');
    let method = parts.next()?.to_owned();
    let raw_target = parts.next()?;
    let path = raw_target
        .split('?')
        .next()
        .unwrap_or(raw_target)
        .to_owned();

    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }

    if !header_values(&headers, "Transfer-Encoding").is_empty() {
        return Some(ParsedHttp::EarlyError {
            status: 400,
            code: "invalid_request",
            allow: None,
        });
    }

    let lengths = header_values(&headers, "Content-Length");
    if lengths.len() > 1 {
        return Some(ParsedHttp::EarlyError {
            status: 400,
            code: "invalid_request",
            allow: None,
        });
    }
    let content_length = if lengths.len() == 1 {
        let raw_len = lengths[0];
        if raw_len.is_empty() || !raw_len.bytes().all(|b| b.is_ascii_digit()) || raw_len.len() > 8 {
            return Some(ParsedHttp::EarlyError {
                status: 400,
                code: "invalid_request",
                allow: None,
            });
        }
        let parsed: usize = match raw_len.parse() {
            Ok(n) => n,
            Err(_) => {
                return Some(ParsedHttp::EarlyError {
                    status: 400,
                    code: "invalid_request",
                    allow: None,
                })
            }
        };
        if parsed > MAX_GITHUB_WEBHOOK_BYTES {
            return Some(ParsedHttp::EarlyError {
                status: 413,
                code: "payload_too_large",
                allow: None,
            });
        }
        parsed
    } else {
        0
    };

    let mut body = buffer.split_off(header_end);
    if body.len() > content_length {
        return Some(ParsedHttp::EarlyError {
            status: 400,
            code: "invalid_request",
            allow: None,
        });
    }
    while body.len() < content_length {
        let need = (content_length - body.len()).min(chunk.len());
        match stream.read(&mut chunk[..need]) {
            Ok(0) | Err(_) => {
                return Some(ParsedHttp::EarlyError {
                    status: 400,
                    code: "invalid_request",
                    allow: None,
                })
            }
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }

    Some(ParsedHttp::Ready {
        method,
        path,
        headers,
        body,
    })
}

fn header_values<'a>(headers: &'a Headers, name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .collect()
}

fn single_header<'a>(headers: &'a Headers, name: &str) -> Result<Option<&'a str>, ()> {
    let vals = header_values(headers, name);
    match vals.len() {
        0 => Ok(None),
        1 => Ok(Some(vals[0])),
        _ => Err(()),
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        503 => "Service Unavailable",
        _ => "Response",
    }
}

fn respond_empty(stream: &mut TcpStream, status: u16) {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        reason_phrase(status)
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.flush();
}

fn respond_json(stream: &mut TcpStream, status: u16, body: &Value, allow: Option<&str>) {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let allow_line = allow.map(|m| format!("Allow: {m}\r\n")).unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {status} {}\r\n{allow_line}Content-Type: application/json\r\n\
         Cache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reason_phrase(status),
        payload.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&payload);
    let _ = stream.flush();
}
