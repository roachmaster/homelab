//! Authenticated loopback-only HTTP/1.1 front door and read-only build history view.

use crate::service::bridge::{
    build_bridge, CiServiceError, CiServicePayload, CiServiceResponse, HistoryQueryArgs,
    PipelinePlanArgs, ResultLookupArgs, RunLookupArgs, ShadowCompareArgs, SubmitArgs,
    VerifiedCallerContext, CONTRACT_VERSION, ROUTE_CANCEL, ROUTE_HISTORY, ROUTE_PIPELINE_PLAN,
    ROUTE_RESULT, ROUTE_SHADOW_COMPARE, ROUTE_STATUS, ROUTE_SUBMIT,
};
use crate::service::config::ServiceMode;
use crate::service::ledger::{RunRecord, RunStatus};
use crate::service::manifest::sha256_hex;
use crate::service::supervisor::SupervisorEngine;
use forge_ci_common::native_policy::{native_policy_sha256, NATIVE_PROFILE};
use forge_ci_common::pipeline_policy::PIPELINE_PROFILE;
use forge_ci_common::strict_json::strict_parse;
use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header, RouteKey};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const DISPATCH_PATH: &str = "/forge/v1/dispatch";
const HISTORY_PATH: &str = "/v1/history";
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_SLOTS: usize = 24;

type Headers = Vec<(String, String)>;

static HISTORY_REQ_SEQ: AtomicU64 = AtomicU64::new(1);

struct HttpRequest {
    method: String,
    path: String,
    query: Option<String>,
    headers: Headers,
    body: Vec<u8>,
    body_error: Option<(u16, &'static str)>,
}

fn header_values<'a>(headers: &'a Headers, name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .collect()
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    let (l, r) = (left.as_bytes(), right.as_bytes());
    if l.len() != r.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in l.iter().zip(r.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn valid_request_token(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= 256
        && !value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ',')
        && value.chars().all(|c| u32::from(c) <= 0xff)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn contains_nul(value: &Value) -> bool {
    match value {
        Value::String(s) => s.contains('\0'),
        Value::Array(items) => items.iter().any(contains_nul),
        Value::Object(map) => map.iter().any(|(k, v)| k.contains('\0') || contains_nul(v)),
        _ => false,
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = find_bytes(&buffer, b"\r\n\r\n") {
            break pos + 4;
        }
        if buffer.len() > MAX_HEADER_BYTES {
            return None;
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
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), Some(q.to_string())),
        None => (target, None),
    };

    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((name, val)) = line.split_once(':') {
            headers.push((name.trim().to_string(), val.trim().to_string()));
        }
    }

    let mut body_error = None;
    let mut content_length = 0usize;
    if !header_values(&headers, "Transfer-Encoding").is_empty() {
        body_error = Some((400, "invalid_request"));
    } else {
        let lengths = header_values(&headers, "Content-Length");
        if lengths.len() > 1 {
            body_error = Some((400, "invalid_request"));
        } else if lengths.len() == 1 {
            match lengths[0].parse::<usize>() {
                Ok(n) if n <= MAX_BODY_BYTES => content_length = n,
                Ok(_) => body_error = Some((413, "payload_too_large")),
                Err(_) => body_error = Some((400, "invalid_request")),
            }
        }
    }

    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length && body_error.is_none() {
        let need = (content_length - body.len()).min(chunk.len());
        match stream.read(&mut chunk[..need]) {
            Ok(0) | Err(_) => {
                body_error = Some((400, "invalid_request"));
                break;
            }
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    if body.len() > content_length && content_length > 0 {
        body.truncate(content_length);
    }

    Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
        body_error,
    })
}

fn respond_with(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    payload: &[u8],
) {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        payload.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(payload);
}

fn respond_json(stream: &mut TcpStream, status: u16, body: &Value, extra: &[(&str, &str)]) {
    let raw = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    respond_with(
        stream,
        status,
        "application/json; charset=utf-8",
        extra,
        &raw,
    );
}

const ALLOWED_FORGE_HEADERS: [&str; 5] = [
    "forge-envelope-version",
    "forge-contract-version",
    "forge-destination",
    "forge-request-id",
    "forge-correlation-id",
];

fn validate_dispatch_headers(
    headers: &Headers,
) -> Result<(String, String, Option<String>), &'static str> {
    for (name, _) in headers {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("forge-") && !ALLOWED_FORGE_HEADERS.contains(&lower.as_str()) {
            return Err("invalid_forge_header");
        }
    }
    if header_values(headers, "Forge-Envelope-Version") != ["1"]
        || header_values(headers, "Forge-Contract-Version") != ["1"]
    {
        return Err("unsupported_envelope_version");
    }
    let destinations = header_values(headers, "Forge-Destination");
    if destinations.len() != 1 || destinations[0].trim().is_empty() {
        return Err("invalid_destination");
    }
    let req_ids = header_values(headers, "Forge-Request-Id");
    if req_ids.len() != 1 || !valid_request_token(req_ids[0]) {
        return Err("invalid_request_id");
    }
    let corr_vals = header_values(headers, "Forge-Correlation-Id");
    if corr_vals.len() > 1 {
        return Err("invalid_correlation_id");
    }
    if let Some(corr) = corr_vals.first() {
        if !valid_request_token(corr) {
            return Err("invalid_correlation_id");
        }
    }
    Ok((
        destinations[0].to_string(),
        req_ids[0].to_string(),
        corr_vals.first().map(|s| (*s).to_string()),
    ))
}

fn decode_dispatch_payload(
    destination: &str,
    raw: &[u8],
) -> Result<CiServicePayload, (u16, String)> {
    if raw.is_empty() || raw.len() > MAX_BODY_BYTES {
        return Err((400, "invalid_request_body".into()));
    }
    let parsed = strict_parse(raw).map_err(|_| (400, "invalid_strict_json".into()))?;
    if contains_nul(&parsed) {
        return Err((400, "invalid_request_body".into()));
    }
    if let Some(declared_dest) = parsed.get("destination").and_then(Value::as_str) {
        if declared_dest != destination {
            return Err((400, "destination_body_mismatch".into()));
        }
    }
    let inner = match parsed.get("payload") {
        Some(v) => v.clone(),
        None => parsed,
    };
    let expected_tag = match destination {
        ROUTE_SUBMIT => "submit",
        ROUTE_STATUS => "status",
        ROUTE_RESULT => "result",
        ROUTE_CANCEL => "cancel",
        ROUTE_HISTORY => "history",
        ROUTE_SHADOW_COMPARE => "shadow_compare",
        ROUTE_PIPELINE_PLAN => "pipeline_plan",
        _ => return Err((404, format!("unknown destination: {destination}"))),
    };
    if let Some(kind) = inner.get("kind").and_then(Value::as_str) {
        if kind != expected_tag {
            return Err((
                400,
                format!("payload kind {kind} conflicts with {destination}"),
            ));
        }
    }

    match destination {
        ROUTE_SUBMIT => serde_json::from_value::<SubmitArgs>(inner)
            .map(CiServicePayload::Submit)
            .map_err(|e| (400, format!("invalid submit payload: {e}"))),
        ROUTE_STATUS => serde_json::from_value::<RunLookupArgs>(inner)
            .map(CiServicePayload::Status)
            .map_err(|e| (400, format!("invalid status payload: {e}"))),
        ROUTE_RESULT => serde_json::from_value::<ResultLookupArgs>(inner)
            .map(CiServicePayload::Result)
            .map_err(|e| (400, format!("invalid result payload: {e}"))),
        ROUTE_CANCEL => serde_json::from_value::<RunLookupArgs>(inner)
            .map(CiServicePayload::Cancel)
            .map_err(|e| (400, format!("invalid cancel payload: {e}"))),
        ROUTE_HISTORY => serde_json::from_value::<HistoryQueryArgs>(inner)
            .map(CiServicePayload::History)
            .map_err(|e| (400, format!("invalid history payload: {e}"))),
        ROUTE_SHADOW_COMPARE => serde_json::from_value::<ShadowCompareArgs>(inner)
            .map(CiServicePayload::ShadowCompare)
            .map_err(|e| (400, format!("invalid shadow_compare payload: {e}"))),
        ROUTE_PIPELINE_PLAN => serde_json::from_value::<PipelinePlanArgs>(inner)
            .map(CiServicePayload::PipelinePlan)
            .map_err(|e| (400, format!("invalid pipeline_plan payload: {e}"))),
        _ => Err((404, format!("unknown destination: {destination}"))),
    }
}

fn content_type_is_json(headers: &Headers) -> bool {
    let values = header_values(headers, "Content-Type");
    if values.len() != 1 {
        return false;
    }
    let media = values[0].split(';').next().unwrap_or("").trim();
    media.eq_ignore_ascii_case("application/json")
}

fn handle_dispatch(engine: Arc<SupervisorEngine>, request: &HttpRequest) -> (u16, Value) {
    if let Some((status, code)) = request.body_error {
        return (status, json!({ "error": code }));
    }
    let (destination, req_id, corr_id) = match validate_dispatch_headers(&request.headers) {
        Ok(parts) => parts,
        Err(code) => return (400, json!({ "error": code })),
    };
    if !content_type_is_json(&request.headers) {
        return (415, json!({ "error": "unsupported_media_type" }));
    }
    let payload = match decode_dispatch_payload(&destination, &request.body) {
        Ok(payload) => payload,
        Err((status, msg)) => {
            return (
                status,
                json!({ "error": if status == 404 { "unknown_route" } else { "invalid_request" }, "detail": msg }),
            );
        }
    };
    let Ok(route) = RouteKey::new(&destination, CONTRACT_VERSION) else {
        return (400, json!({ "error": "invalid_destination" }));
    };
    let Ok(mut header) = Header::new(route, &req_id) else {
        return (400, json!({ "error": "invalid_request_id" }));
    };
    if let Some(corr) = corr_id {
        if let Ok(with_corr) = header.clone().with_correlation_id(corr) {
            header = with_corr;
        }
    }
    let Ok(bridge) = build_bridge(engine) else {
        return (503, json!({ "error": "bridge_unavailable" }));
    };
    match bridge.dispatch(
        Envelope::new(header, payload),
        &VerifiedCallerContext::authenticated(),
    ) {
        Ok(resp) => {
            let status = match &resp.payload {
                CiServiceResponse::Submitted { created: true, .. } => 202,
                _ => 200,
            };
            (
                status,
                json!({
                    "protocol_version": 1,
                    "destination": resp.header.route().destination(),
                    "contract_version": resp.header.route().version(),
                    "request_id": resp.header.request_id(),
                    "correlation_id": resp.header.correlation_id(),
                    "payload": resp.payload,
                }),
            )
        }
        Err(DispatchError::UnknownRoute(_)) => (404, json!({ "error": "unknown_route" })),
        Err(DispatchError::Admission(_)) => (403, json!({ "error": "forbidden" })),
        Err(DispatchError::PayloadMismatch(_)) => (400, json!({ "error": "payload_mismatch" })),
        Err(DispatchError::Handler(err)) => match err {
            CiServiceError::InvalidRequest(m) => {
                (400, json!({ "error": "invalid_request", "detail": m }))
            }
            CiServiceError::Conflict(m) => (409, json!({ "error": "conflict", "detail": m })),
            CiServiceError::NotFound(m) => (404, json!({ "error": "not_found", "detail": m })),
            CiServiceError::Storage(m) => {
                (503, json!({ "error": "storage_unavailable", "detail": m }))
            }
        },
    }
}

fn parse_history_query(query: Option<&str>) -> Result<HistoryQueryArgs, String> {
    let mut args = HistoryQueryArgs::default();
    let Some(raw) = query else {
        return Ok(args);
    };
    for pair in raw.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "limit" => {
                let parsed = v
                    .parse::<usize>()
                    .map_err(|_| "invalid limit query param".to_string())?;
                args.limit = Some(parsed);
            }
            "branch_scope" => {
                args.branch_scope = Some(v.to_string());
            }
            "status" => {
                let parsed: RunStatus = serde_json::from_str(&format!("\"{v}\""))
                    .map_err(|_| "invalid status query param".to_string())?;
                args.status = Some(parsed);
            }
            _ => return Err(format!("unsupported query param: {k}")),
        }
    }
    Ok(args)
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

fn render_history_html(
    runs: &[RunRecord],
    next_run_number: u64,
    active_run: Option<u64>,
    queue_depth: usize,
) -> String {
    let mut html = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Forge CI Verifier History</title></head><body>\
         <h1>Forge CI Verifier History</h1>",
    );
    html.push_str(&format!(
        "<p>Next run: #{next_run_number} | Active run: {} | Queued: {queue_depth}</p>",
        active_run
            .map(|n| format!("#{n}"))
            .unwrap_or_else(|| "none".to_string())
    ));
    html.push_str(
        "<table><thead><tr><th>Run</th><th>Action ID</th><th>Scope</th>\
         <th>Status</th><th>Verdict</th><th>Cleanup</th><th>Exit</th>\
         <th>Manifest SHA-256</th></tr></thead><tbody>",
    );
    for run in runs {
        let short_manifest = &run.gate_manifest_sha256[..run.gate_manifest_sha256.len().min(12)];
        let status_json = serde_json::to_string(&run.status).unwrap_or_default();
        let verdict_json = serde_json::to_string(&run.verdict).unwrap_or_default();
        html.push_str(&format!(
            "<tr><td>#{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            run.run_number,
            html_escape(&run.action_id),
            html_escape(&run.branch_scope),
            html_escape(status_json.trim_matches('"')),
            html_escape(verdict_json.trim_matches('"')),
            run.cleanup_confirmed,
            run.exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "-".to_string()),
            html_escape(short_manifest),
        ));
    }
    html.push_str("</tbody></table></body></html>");
    html
}

fn handle_history(engine: Arc<SupervisorEngine>, stream: &mut TcpStream, request: &HttpRequest) {
    let query = match parse_history_query(request.query.as_deref()) {
        Ok(q) => q,
        Err(msg) => {
            respond_json(
                stream,
                400,
                &json!({ "error": "invalid_query", "detail": msg }),
                &[],
            );
            return;
        }
    };
    let req_id = format!(
        "history-{}",
        HISTORY_REQ_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let route = RouteKey::new(ROUTE_HISTORY, CONTRACT_VERSION).expect("static valid route");
    let header = Header::new(route, req_id).expect("valid req_id");
    let Ok(bridge) = build_bridge(engine) else {
        respond_json(stream, 503, &json!({ "error": "bridge_unavailable" }), &[]);
        return;
    };
    match bridge.dispatch(
        Envelope::new(header, CiServicePayload::History(query)),
        &VerifiedCallerContext::authenticated(),
    ) {
        Ok(resp) => {
            if let CiServiceResponse::History {
                runs,
                next_run_number,
                active_run,
                queue_depth,
            } = resp.payload
            {
                let wants_html = header_values(&request.headers, "Accept")
                    .iter()
                    .any(|a| a.contains("text/html"));
                if wants_html {
                    let body = render_history_html(&runs, next_run_number, active_run, queue_depth);
                    respond_with(
                        stream,
                        200,
                        "text/html; charset=utf-8",
                        &[],
                        body.as_bytes(),
                    );
                } else {
                    respond_json(
                        stream,
                        200,
                        &json!({
                            "protocol_version": 1,
                            "next_run_number": next_run_number,
                            "active_run": active_run,
                            "queue_depth": queue_depth,
                            "runs": runs,
                        }),
                        &[],
                    );
                }
            }
        }
        Err(err) => respond_json(
            stream,
            503,
            &json!({ "error": "history_unavailable", "detail": err.to_string() }),
            &[],
        ),
    }
}

fn handle_connection(mut stream: TcpStream, engine: Arc<SupervisorEngine>, token: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Some(request) = read_http_request(&mut stream) else {
        return;
    };

    if request.method == "GET" && request.path == "/readyz" {
        let ready = !engine.is_stopping();
        respond_json(
            &mut stream,
            if ready { 200 } else { 503 },
            &json!({ "ready": ready }),
            &[],
        );
        return;
    }

    let expected_auth = format!("Bearer {token}");
    let auths = header_values(&request.headers, "Authorization");
    let authorized = if request.path == DISPATCH_PATH {
        auths.len() == 1 && constant_time_eq(auths[0], &expected_auth)
    } else {
        auths.iter().any(|v| constant_time_eq(v, &expected_auth))
    };
    if !authorized {
        respond_json(&mut stream, 401, &json!({ "error": "unauthorized" }), &[]);
        return;
    }

    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/health") => {
            let stats = engine.stats();
            let stopping = engine.is_stopping();
            let status = if stopping { 503 } else { 200 };
            let verifies = engine.config().mode == ServiceMode::Verification;
            respond_json(
                &mut stream,
                status,
                &json!({
                    "ready": !stopping,
                    "mode": engine.config().mode,
                    "pipeline_plan_profile": PIPELINE_PROFILE,
                    "verification_profile": verifies.then_some(NATIVE_PROFILE),
                    "policy_sha256": verifies.then(native_policy_sha256),
                    "active_run": stats.active_run,
                    "queue_depth": stats.queue_depth,
                    "next_run_number": stats.next_run_number,
                }),
                &[],
            );
        }
        ("POST", DISPATCH_PATH) => {
            let (status, body) = handle_dispatch(engine, &request);
            respond_json(&mut stream, status, &body, &[]);
        }
        (_, DISPATCH_PATH) => {
            respond_json(
                &mut stream,
                405,
                &json!({ "error": "method_not_allowed" }),
                &[("Allow", "POST")],
            );
        }
        ("GET", HISTORY_PATH) => {
            handle_history(engine, &mut stream, &request);
        }
        (_, HISTORY_PATH) => {
            respond_json(
                &mut stream,
                405,
                &json!({ "error": "method_not_allowed" }),
                &[("Allow", "GET")],
            );
        }
        _ => {
            respond_json(&mut stream, 404, &json!({ "error": "not_found" }), &[]);
        }
    }
}

/// Bind a loopback-only HTTP/1.1 listener and serve until `stop` becomes true.
pub fn bind_loopback(
    addr: std::net::SocketAddr,
) -> Result<(TcpListener, std::net::SocketAddr), String> {
    if !addr.ip().is_loopback() {
        return Err(format!("refusing non-loopback bind address {addr}"));
    }
    let listener = TcpListener::bind(addr).map_err(|e| format!("bind {addr}: {e}"))?;
    let local = listener
        .local_addr()
        .map_err(|e| format!("local_addr: {e}"))?;
    if !local.ip().is_loopback() {
        return Err(format!("bound address {local} is not loopback"));
    }
    Ok((listener, local))
}

/// Compute bearer token digest fingerprint for non-secret diagnostics.
pub fn token_fingerprint(token: &str) -> String {
    sha256_hex(token.as_bytes())[..12].to_string()
}

/// Serve requests over `listener` until `stop` is set, bounding concurrent slots cleanly.
pub fn serve(
    listener: TcpListener,
    engine: Arc<SupervisorEngine>,
    token: Arc<String>,
    stop: Arc<AtomicBool>,
) {
    let _ = listener.set_nonblocking(true);
    let active_slots = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if active_slots.load(Ordering::SeqCst) >= MAX_SLOTS {
                    drop(stream);
                    continue;
                }
                let _ = stream.set_nonblocking(false);
                let eng = Arc::clone(&engine);
                let tok = Arc::clone(&token);
                let slots = Arc::clone(&active_slots);
                slots.fetch_add(1, Ordering::SeqCst);
                let _ = thread::Builder::new()
                    .name("forge-ci-http".into())
                    .spawn(move || {
                        handle_connection(stream, eng, &tok);
                        slots.fetch_sub(1, Ordering::SeqCst);
                    });
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

#[cfg(test)]
#[path = "server_test.rs"]
mod tests;
