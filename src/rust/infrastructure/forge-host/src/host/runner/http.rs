//! The runner's HTTP surface (runner.py): bearer auth on every
//! path, GET /health, and the versioned POST /v1/dispatch that
//! routes by Forge-Destination prefix to the Jenkins, work,
//! usage, and Drive packet APIs. Destinations owned by the retired
//! runner-comms modules (chat history, mail, model runs) fall
//! through to the chat-history failure shape, exactly as an
//! unknown destination does in Python; the comms surfaces
//! themselves are deleted, not ported.
//!
//! Wire discipline mirrors runner.py + chat_history_api.py:
//! exactly one Authorization header on the dispatch path,
//! request-id validation (single header, bounded, no
//! whitespace/control/comma, latin-1 -> UTF-8), the Forge-*
//! header allowlist with envelope/contract versions pinned to
//! "1", strict JSON bodies (duplicate keys rejected, no NUL)
//! under a per-API byte limit, and the 2MiB response cap with
//! the API's own 503 failure as the fallback body.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use forge_work::drive_packet::{self, DrivePacketDispatchPort, DrivePacketError};
use forge_work::github_ingress::{self, GitHubIngestError};
use forge_work::work_api::{self, WorkApiService};
use forge_work::WorkError;

pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SLOTS: usize = 24;
const DISPATCH_PATH: &str = "/v1/dispatch";
const CANONICAL_DISPATCH: &str = "/forge/v1/dispatch";

mod github_ingest;
mod release_publish;
mod release_staging;
pub use github_ingest::{
    load_github_ingress_credentials, load_github_observer_credentials, GitHubObserverIngress,
};
pub use release_publish::{load_release_publish_token, ReleasePublisher};
pub use release_staging::{
    load_artifact_fetch_role_tokens, load_service_stager_token, GlobalReleaseDirReader,
    ReleaseArtifactFetchIngress, ServiceStagerIngress,
};

pub struct Services {
    pub release_publisher: Option<ReleasePublisher>,
    pub service_stager: Option<ServiceStagerIngress>,
    pub artifact_fetch: Option<ReleaseArtifactFetchIngress>,
    pub github_observer: Option<GitHubObserverIngress>,
    pub workspace: forge_postgres::PgConfig,
    pub work: Option<Arc<WorkApiService>>,
    pub usage: Option<Arc<forge_usage::api::UsageService>>,
    pub drive_packets: Option<Arc<dyn DrivePacketDispatchPort>>,
}

type Headers = Vec<(String, String)>;

pub(crate) fn header_values<'a>(headers: &'a Headers, name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

/// request_id() from chat_history_api.py.
fn request_id(headers: &Headers) -> Option<String> {
    let values = header_values(headers, "Forge-Request-Id");
    if values.len() != 1 {
        return None;
    }
    let value = values[0];
    if value.is_empty() || value.chars().count() > 256 {
        return None;
    }
    if value
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == ',')
    {
        return None;
    }
    // The value must survive a latin-1 -> UTF-8 round trip.
    let bytes: Option<Vec<u8>> = value.chars().map(|c| u8::try_from(c as u32).ok()).collect();
    let bytes = bytes?;
    String::from_utf8(bytes).ok()?;
    Some(value.to_string())
}

const FORGE_HEADERS: [&str; 4] = [
    "forge-envelope-version",
    "forge-contract-version",
    "forge-destination",
    "forge-request-id",
];

/// dispatch_destination() from chat_history_api.py.
fn dispatch_destination(headers: &Headers) -> Result<String, ()> {
    for (name, _) in headers {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("forge-") && !FORGE_HEADERS.contains(&lower.as_str()) {
            return Err(());
        }
    }
    if header_values(headers, "Forge-Envelope-Version") != ["1"]
        || header_values(headers, "Forge-Contract-Version") != ["1"]
    {
        return Err(());
    }
    let destinations = header_values(headers, "Forge-Destination");
    if destinations.len() != 1 {
        return Err(());
    }
    Ok(destinations[0].to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Api {
    Work,
    Usage,
    DrivePacket,
    GitHubIngest,
    History,
}

fn select_api(headers: &Headers) -> Api {
    let destinations = header_values(headers, "Forge-Destination");
    if work_api::handles(headers) {
        Api::Work
    } else if destinations
        .iter()
        .any(|value| forge_usage::api::handles(value))
    {
        Api::Usage
    } else if destinations
        .iter()
        .any(|value| drive_packet::handles(value))
    {
        Api::DrivePacket
    } else if destinations
        .iter()
        .any(|value| github_ingress::handles(value))
    {
        Api::GitHubIngest
    } else {
        Api::History
    }
}

fn history_failed(correlation: Option<&str>, status: u16, code: &str) -> (u16, Value) {
    let Some(correlation) = correlation else {
        return (status, json!({"error": "invalid_request"}));
    };
    let code = match (status, code) {
        (400 | 413 | 415, _) => "invalid_request",
        (401 | 403, _) => "denied",
        (404, _) => "not_found",
        (409, _) => "revision_conflict",
        _ => "unavailable",
    };
    let status = if code == "unavailable" { 503 } else { status };
    (
        status,
        json!({
            "protocol_version": 1,
            "event": {
                "kind": "chat_history_failed",
                "request_id": correlation,
                "code": code,
            },
        }),
    )
}

fn failed(api: Api, correlation: Option<&str>, status: u16, code: &str) -> (u16, Value) {
    match api {
        Api::Work => work_api::failed(correlation, &WorkError::rejected(status, code.to_string())),
        Api::Usage => forge_usage::api::failed(
            correlation,
            &forge_usage::store::RejectedError::new(status, code),
        ),
        Api::DrivePacket => drive_packet::failed(
            correlation,
            &DrivePacketError::rejected(status, code_static(code), code),
        ),
        Api::GitHubIngest => github_ingress::failed(
            correlation,
            &GitHubIngestError::rejected(status, code_static(code), code),
        ),
        Api::History => history_failed(correlation, status, code),
    }
}

fn code_static(code: &str) -> &'static str {
    match code {
        "invalid_request" => "invalid_request",
        "denied" => "denied",
        "not_found" => "not_found",
        "conflict" => "conflict",
        _ => "unavailable",
    }
}

fn usage_store_failed(
    correlation: Option<&str>,
    error: &forge_usage::store::UsageStoreError,
) -> (u16, Value) {
    use forge_usage::store::UsageStoreError;
    let rejected = match error {
        UsageStoreError::Rejected(rejected) => rejected.clone(),
        UsageStoreError::Value(_) => forge_usage::store::RejectedError::new(400, "invalid_request"),
        UsageStoreError::Unavailable(_) => {
            forge_usage::store::RejectedError::new(503, "unavailable")
        }
    };
    forge_usage::api::failed(correlation, &rejected)
}

fn contains_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(contains_nul),
        Value::Object(map) => map
            .iter()
            .any(|(key, value)| key.contains('\0') || contains_nul(value)),
        _ => false,
    }
}

/// read_json_body() from runner.py, over the already-read body
/// bytes: the caller enforces the transport-level header rules.
pub(crate) fn parse_body(raw: &[u8], limit: usize) -> Result<Value, ()> {
    if raw.is_empty() || raw.len() > limit {
        return Err(());
    }
    let value = forge_ci_common::strict_json::strict_parse(raw).map_err(|_| ())?;
    let reencoded = serde_json::to_string(&value).map_err(|_| ())?;
    if reencoded.len() > limit || contains_nul(&value) {
        return Err(());
    }
    Ok(value)
}

pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) headers: Headers,
    pub(crate) body: Vec<u8>,
    pub(crate) body_headers_ok: bool,
    pub(crate) body_error: Option<(u16, &'static str)>,
}

/// One HTTP/1.1 request read under the runner's discipline:
/// bounded header block, a single Content-Type of
/// application/json, a single decimal Content-Length, and no
/// Transfer-Encoding. Body rule violations are reported via
/// `body_headers_ok` so the caller can answer with the selected
/// API's failure envelope, as runner.py does.
fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > 64 * 1024 {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split(' ');
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers: Headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let content_types: Vec<&str> = header_values(&headers, "Content-Type")
        .into_iter()
        .collect();
    let content_type_ok = content_types.len() == 1
        && content_types[0]
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json");
    let lengths = header_values(&headers, "Content-Length");
    let length_ok = lengths.len() == 1
        && !lengths[0].is_empty()
        && lengths[0].starts_with(|c: char| c.is_ascii_digit() && c != '0')
        && lengths[0].chars().all(|c| c.is_ascii_digit())
        && lengths[0].len() <= 7;
    let transfer_ok = header_values(&headers, "Transfer-Encoding").is_empty();
    let body_headers_ok = content_type_ok && length_ok && transfer_ok;
    let length: usize = if length_ok {
        lengths[0].parse().unwrap_or(0)
    } else {
        0
    };
    let body_error = if !content_type_ok {
        Some((415, "json_required"))
    } else if !length_ok || !transfer_ok || length > MAX_RESPONSE_BYTES {
        Some((413, "invalid_body_size"))
    } else {
        None
    };
    let length = if body_error.is_none() { length } else { 0 };
    let mut body = buffer.split_off(header_end);
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    body.truncate(length);
    let body_headers_ok = body_headers_ok && body_error.is_none() && body.len() == length;
    Some(Request {
        method,
        path,
        headers,
        body,
        body_headers_ok,
        body_error,
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn respond(stream: &mut TcpStream, status: u16, body: &Value) {
    respond_with_allow(stream, status, body, None);
}

fn respond_with_allow(stream: &mut TcpStream, status: u16, body: &Value, allow: Option<&str>) {
    let payload = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        503 => "Service Unavailable",
        _ => "Response",
    };
    let allow_line = allow
        .map(|methods| format!("Allow: {methods}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\n{allow_line}Content-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(payload.as_bytes());
    let _ = stream.flush();
}

fn plan_submission(command: &work_api::WorkCommand) -> bool {
    matches!(command, work_api::WorkCommand::Submit(input) if input.mode == "plan"
        && !input.auto_repair && input.delivery_admission.is_none()
        && input.task_kind == "feature" && input.defect.is_none()
        && input.workflow_policy_id.is_none() && input.workflow_policy_digest.is_some())
}

#[allow(clippy::too_many_arguments)]
fn dispatch(
    services: &Services,
    headers: &Headers,
    raw_body: &[u8],
    body_headers_ok: bool,
    canonical_path: bool,
    task_submit_only: bool,
    control_only: bool,
    drive_packet_only: bool,
    github_observer_only: bool,
) -> (u16, Value) {
    let api = select_api(headers);
    let correlation = request_id(headers);
    let Some(correlation) = correlation else {
        return failed(api, None, 400, "invalid_request");
    };
    let correlation = correlation.as_str();
    match api {
        Api::Work => {
            if drive_packet_only || github_observer_only {
                return failed(api, Some(correlation), 403, "denied");
            }
            let (route, versions) = match work_api::destination(headers) {
                Ok(pair) => pair,
                Err(error) => return work_api::failed(Some(correlation), &error),
            };
            if !body_headers_ok {
                return failed(api, Some(correlation), 400, "invalid_request");
            }
            let body = match parse_body(raw_body, work_api::MAX_REQUEST_BYTES) {
                Ok(body) => body,
                Err(()) => return failed(api, Some(correlation), 400, "invalid_request"),
            };
            let command = match work_api::decode(route, correlation, &body) {
                Ok(command) => command,
                Err(error) => {
                    return work_api::defect_metadata_response(
                        work_api::failed(Some(correlation), &error),
                        versions.defect_metadata,
                    )
                }
            };
            if control_only
                && !matches!(&command, work_api::WorkCommand::Cancel(_))
                && !matches!(&command,work_api::WorkCommand::PlanDecide(plan) if !plan.auto_repair && matches!(plan.decision.as_str(),"resume"|"revise"))
            {
                return failed(api, Some(correlation), 403, "denied");
            }
            if task_submit_only && !plan_submission(&command) {
                return failed(api, Some(correlation), 403, "denied");
            }
            let Some(service) = &services.work else {
                return failed(api, Some(correlation), 503, "unavailable");
            };
            let response = match service.dispatch(route, correlation, command, versions.delivery) {
                Ok(response) => {
                    let response = work_api::delivery_response(response, versions.delivery);
                    let response = work_api::retry_events_response(response, versions.retry_events);
                    work_api::event_attribution_response(response, versions.event_attribution)
                }
                Err(error) => work_api::failed(Some(correlation), &error),
            };
            work_api::defect_metadata_response(response, versions.defect_metadata)
        }
        Api::Usage => {
            if task_submit_only || control_only || drive_packet_only || github_observer_only {
                return failed(api, Some(correlation), 403, "denied");
            }
            let destination = match dispatch_destination(headers) {
                Ok(destination) => destination,
                Err(()) => return failed(api, Some(correlation), 400, "invalid_request"),
            };
            let route = match forge_usage::api::destination(&destination) {
                Ok(route) => route,
                Err(error) => return forge_usage::api::failed(Some(correlation), &error),
            };
            if !body_headers_ok {
                return failed(api, Some(correlation), 400, "invalid_request");
            }
            let body = match parse_body(raw_body, forge_usage::api::MAX_REQUEST_BYTES) {
                Ok(body) => body,
                Err(()) => return failed(api, Some(correlation), 400, "invalid_request"),
            };
            let command = match forge_usage::api::decode(route, correlation, &body) {
                Ok(command) => command,
                Err(error) => return forge_usage::api::failed(Some(correlation), &error),
            };
            match forge_usage::api::dispatch(
                route,
                correlation,
                &command,
                services.usage.as_deref(),
            ) {
                Ok(response) => response,
                Err(error) => usage_store_failed(Some(correlation), &error),
            }
        }
        Api::DrivePacket => {
            if !canonical_path {
                return failed(api, Some(correlation), 404, "not_found");
            }
            if task_submit_only || control_only || github_observer_only {
                return failed(api, Some(correlation), 403, "denied");
            }
            let destination = match dispatch_destination(headers) {
                Ok(destination) => destination,
                Err(()) => return failed(api, Some(correlation), 400, "invalid_request"),
            };
            let route = match drive_packet::destination(&destination) {
                Ok(route) => route,
                Err(error) => return drive_packet::failed(Some(correlation), &error),
            };
            if !body_headers_ok {
                return failed(api, Some(correlation), 400, "invalid_request");
            }
            let body = match parse_body(raw_body, drive_packet::MAX_REQUEST_BYTES) {
                Ok(body) => body,
                Err(()) => return failed(api, Some(correlation), 400, "invalid_request"),
            };
            let command = match drive_packet::decode(route, correlation, &body) {
                Ok(command) => command,
                Err(error) => return drive_packet::failed(Some(correlation), &error),
            };
            let Some(service) = &services.drive_packets else {
                return failed(api, Some(correlation), 503, "unavailable");
            };
            match service.dispatch_route(route, correlation, command) {
                Ok(outcome) => drive_packet::dispatch_response(&outcome),
                Err(error) => drive_packet::failed(Some(correlation), &error),
            }
        }
        Api::GitHubIngest => {
            if !canonical_path {
                return failed(api, Some(correlation), 404, "not_found");
            }
            if !github_observer_only {
                return failed(api, Some(correlation), 403, "denied");
            }
            let Some(ingress) = &services.github_observer else {
                return failed(api, Some(correlation), 403, "denied");
            };
            github_ingest::dispatch_registered(
                ingress,
                headers,
                raw_body,
                body_headers_ok,
                correlation,
            )
        }
        Api::History => failed(api, Some(correlation), 404, "not_found"),
    }
}

fn task_submit_route(method: &str, path: &str, headers: &Headers) -> bool {
    method == "POST"
        && matches!(path, DISPATCH_PATH | CANONICAL_DISPATCH)
        && dispatch_destination(headers).as_deref() == Ok("ide.work.submit")
}

fn drive_packet_route(method: &str, path: &str, headers: &Headers) -> bool {
    method == "POST"
        && path == CANONICAL_DISPATCH
        && dispatch_destination(headers)
            .ok()
            .is_some_and(|dest| drive_packet::handles(&dest))
}

fn handle_connection(
    mut stream: TcpStream,
    services: &Services,
    token: &str,
    task_submit_token: Option<&str>,
    control_token: Option<&str>,
    drive_packet_token: Option<&str>,
    ready: &AtomicBool,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    // Auth first, for every path (runner.py's handle_request).
    let authorization = header_values(&request.headers, "Authorization");
    let dispatch_path = matches!(request.path.as_str(), DISPATCH_PATH | CANONICAL_DISPATCH);
    if header_values(&request.headers, "Forge-Destination")
        .contains(&forge_work::release_publication::DESTINATION)
    {
        let (status, body) = release_publish::dispatch(services, &request, &authorization);
        respond(&mut stream, status, &body);
        return;
    }
    if header_values(&request.headers, "Forge-Destination")
        .contains(&forge_work::release_staging::RESTART_REQUEST_DESTINATION)
    {
        let (status, body, allow) =
            release_staging::dispatch_restart_request(services, &request, &authorization);
        respond_with_allow(&mut stream, status, &body, allow);
        return;
    }
    if header_values(&request.headers, "Forge-Destination")
        .contains(&forge_work::release_staging::ARTIFACT_FETCH_DESTINATION)
    {
        let (status, body, allow) =
            release_staging::dispatch_artifact_fetch(services, &request, &authorization);
        respond_with_allow(&mut stream, status, &body, allow);
        return;
    }

    let authorized = if dispatch_path {
        authorization.len() == 1 && constant_time_eq(authorization[0], &format!("Bearer {token}"))
    } else {
        authorization
            .iter()
            .any(|value| constant_time_eq(value, &format!("Bearer {token}")))
    };
    let task_submit_only = !authorized
        && authorization.len() == 1
        && task_submit_token
            .is_some_and(|token| constant_time_eq(authorization[0], &format!("Bearer {token}")));
    if task_submit_only && !task_submit_route(&request.method, &request.path, &request.headers) {
        respond(&mut stream, 403, &json!({"error": "denied"}));
        return;
    }
    let control_only = !authorized
        && authorization.len() == 1
        && control_token
            .is_some_and(|token| constant_time_eq(authorization[0], &format!("Bearer {token}")));
    if control_only
        && !(request.method == "POST"
            && request.path == CANONICAL_DISPATCH
            && matches!(
                dispatch_destination(&request.headers).as_deref(),
                Ok("ide.work.cancel" | "ide.work.plan.decide")
            ))
    {
        respond(&mut stream, 403, &json!({"error":"denied"}));
        return;
    }
    let drive_packet_only = !authorized
        && authorization.len() == 1
        && drive_packet_token
            .is_some_and(|tok| constant_time_eq(authorization[0], &format!("Bearer {tok}")));
    if drive_packet_only && !drive_packet_route(&request.method, &request.path, &request.headers) {
        respond(&mut stream, 403, &json!({"error": "denied"}));
        return;
    }
    let github_observer_only = !authorized
        && services
            .github_observer
            .as_ref()
            .is_some_and(|ingress| ingress.matches_bearer(&authorization));
    if github_observer_only {
        if request.path != CANONICAL_DISPATCH {
            respond(&mut stream, 404, &json!({"error": "not_found"}));
            return;
        }
        if request.method != "POST" {
            respond_with_allow(
                &mut stream,
                405,
                &json!({"error": "method_not_allowed"}),
                Some("POST"),
            );
            return;
        }
        if select_api(&request.headers) != Api::GitHubIngest {
            respond(&mut stream, 403, &json!({"error": "denied"}));
            return;
        }
    }
    if !authorized
        && !task_submit_only
        && !control_only
        && !drive_packet_only
        && !github_observer_only
    {
        if select_api(&request.headers) == Api::GitHubIngest {
            respond(&mut stream, 403, &json!({"error": "denied"}));
            return;
        }
        respond(&mut stream, 401, &json!({"error": "unauthorized"}));
        return;
    }
    if request.method == "GET" && request.path == "/health" {
        if ready.load(Ordering::SeqCst) {
            respond(&mut stream, 200, &json!({"worker_ready": true}));
        } else {
            respond(&mut stream, 503, &json!({"worker_ready": false}));
        }
        return;
    }
    if request.method == "POST" && request.path == "/v1/workspace" {
        let result = if let Some((status, code)) = request.body_error {
            Err(WorkError::rejected(status, code))
        } else if request.body_headers_ok {
            parse_body(&request.body, MAX_RESPONSE_BYTES)
                .map_err(|()| WorkError::rejected(400, "invalid_workspace_json"))
                .and_then(|body| {
                    forge_postgres::workspace_store::dispatch(&services.workspace, &body)
                })
        } else {
            Err(WorkError::rejected(400, "invalid_workspace_json"))
        };
        let (status, body) = match result {
            Ok(body) => (200, body),
            Err(WorkError::Rejected { status, code }) => (status, json!({"error":code})),
            Err(_) => (503, json!({"error":"database_unavailable"})),
        };
        respond(&mut stream, status, &body);
        return;
    }
    if request.method == "POST" && dispatch_path {
        let (status, body) = dispatch(
            services,
            &request.headers,
            &request.body,
            request.body_headers_ok,
            request.path == CANONICAL_DISPATCH,
            task_submit_only,
            control_only,
            drive_packet_only,
            github_observer_only,
        );
        if serde_json::to_string(&body)
            .map(|text| text.len())
            .unwrap_or(0)
            > MAX_RESPONSE_BYTES
        {
            let api = select_api(&request.headers);
            let correlation = request_id(&request.headers);
            let (status, body) = failed(api, correlation.as_deref(), 503, "unavailable");
            respond(&mut stream, status, &body);
            return;
        }
        respond(&mut stream, status, &body);
        return;
    }
    respond(&mut stream, 404, &json!({"error": "not_found"}));
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        difference |= a ^ b;
    }
    difference == 0
}

/// The accept loop: at most 24 in-flight connections, a refused
/// slot shuts the connection down unhandled, as runner.py's
/// process_request does.
pub fn serve(
    listener: TcpListener,
    services: Arc<Services>,
    token: Arc<String>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    serve_with_task_submission(listener, services, token, None, ready, stop)
}

pub fn serve_with_task_submission(
    listener: TcpListener,
    services: Arc<Services>,
    token: Arc<String>,
    task_submit_token: Option<Arc<String>>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    serve_with_credentials(
        listener,
        services,
        token,
        task_submit_token,
        None,
        ready,
        stop,
    )
}

/// Serve scoped worker credentials with independent submission and control authority.
pub fn serve_with_credentials(
    listener: TcpListener,
    services: Arc<Services>,
    token: Arc<String>,
    task_submit_token: Option<Arc<String>>,
    control_token: Option<Arc<String>>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    serve_with_scoped_credentials(
        listener,
        services,
        token,
        task_submit_token,
        control_token,
        None,
        ready,
        stop,
    )
}

/// Serve operator, task-submission, task-control, and Drive-packet scoped credentials.
#[allow(clippy::too_many_arguments)]
pub fn serve_with_scoped_credentials(
    listener: TcpListener,
    services: Arc<Services>,
    token: Arc<String>,
    task_submit_token: Option<Arc<String>>,
    control_token: Option<Arc<String>>,
    drive_packet_token: Option<Arc<String>>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let _ = listener.set_nonblocking(true);
    let slots = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if slots.load(Ordering::SeqCst) >= MAX_SLOTS {
                    drop(stream);
                    continue;
                }
                slots.fetch_add(1, Ordering::SeqCst);
                let slots = Arc::clone(&slots);
                let services = Arc::clone(&services);
                let token = Arc::clone(&token);
                let ready = Arc::clone(&ready);
                let task_submit_token = task_submit_token.clone();
                let control_token = control_token.clone();
                let drive_packet_token = drive_packet_token.clone();
                std::thread::spawn(move || {
                    handle_connection(
                        stream,
                        &services,
                        &token,
                        task_submit_token.as_deref().map(String::as_str),
                        control_token.as_deref().map(String::as_str),
                        drive_packet_token.as_deref().map(String::as_str),
                        &ready,
                    );
                    slots.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// configured_listener() from runner.py.
pub fn configured_listener(
    environ: &std::collections::HashMap<String, String>,
) -> Result<(u16, bool), String> {
    let raw_port = environ
        .get("FORGE_RUNNER_PORT")
        .cloned()
        .unwrap_or_else(|| "18083".to_string());
    if raw_port.is_empty() || !raw_port.is_ascii() || !raw_port.chars().all(|c| c.is_ascii_digit())
    {
        return Err("Invalid configured runner port".to_string());
    }
    let port: u32 = raw_port
        .parse()
        .map_err(|_| "Invalid configured runner port".to_string())?;
    if !(1..=65535).contains(&port) {
        return Err("Invalid configured runner port".to_string());
    }
    let api_only = environ
        .get("FORGE_RUNNER_API_ONLY")
        .cloned()
        .unwrap_or_else(|| "0".to_string());
    if api_only != "0" && api_only != "1" {
        return Err("Invalid configured API-only mode".to_string());
    }
    Ok((port as u16, api_only == "1"))
}

/// The runner token: CREDENTIALS_DIRECTORY/runner.token,
/// stripped, 32..=128 hex characters.
pub fn load_token(environ: &std::collections::HashMap<String, String>) -> Result<String, String> {
    let directory = environ
        .get("CREDENTIALS_DIRECTORY")
        .ok_or("CREDENTIALS_DIRECTORY is not set")?;
    let raw = std::fs::read_to_string(format!("{directory}/runner.token"))
        .map_err(|error| format!("Unable to read runner credentials: {error}"))?;
    let token = raw.trim().to_string();
    if token.len() < 32 || token.len() > 128 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid runner credentials".to_string());
    }
    Ok(token)
}

/// Optional independently generated systemd credential for submitting plans only.
pub fn load_task_submit_token(
    env: &std::collections::HashMap<String, String>,
    runner_token: &str,
) -> Result<Option<String>, String> {
    load_scoped_token(env, "task-submit.token", &[runner_token])
}

/// Keep control credentials independent of the operator and submission-only roles.
pub fn load_task_control_token(
    env: &std::collections::HashMap<String, String>,
    runner: &str,
    submit: Option<&str>,
) -> Result<Option<String>, String> {
    let mut reserved = vec![runner];
    reserved.extend(submit);
    load_scoped_token(env, "task-control.token", &reserved)
}

/// Independent least-privilege credential scoped exclusively to `POST /forge/v1/dispatch`
/// with `Forge-Destination: drive.packet.notify`.
pub fn load_drive_packet_token(
    env: &std::collections::HashMap<String, String>,
    runner: &str,
    submit: Option<&str>,
    control: Option<&str>,
) -> Result<Option<String>, String> {
    let mut reserved = vec![runner];
    reserved.extend(submit);
    reserved.extend(control);
    load_scoped_token(env, "drive-packet.token", &reserved)
}

fn load_scoped_token(
    env: &std::collections::HashMap<String, String>,
    file: &str,
    reserved: &[&str],
) -> Result<Option<String>, String> {
    let directory = env
        .get("CREDENTIALS_DIRECTORY")
        .ok_or("CREDENTIALS_DIRECTORY is not set")?;
    let path = std::path::Path::new(directory).join(file);
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Unable to read task submission credentials".into()),
    };
    let token = raw.trim();
    if !(32..=128).contains(&token.len())
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
        || reserved.iter().any(|other| constant_time_eq(token, other))
    {
        return Err("Invalid independent task submission credential".into());
    }
    Ok(Some(token.into()))
}

/// Loads and freezes one work config document (the runner's
/// work and usage configs are independent loads of the same
/// shape).
pub fn load_work_config(path: &str) -> Result<forge_work::work_config::WorkApiConfig, String> {
    let raw = std::fs::read(path)
        .map_err(|error| format!("Unable to read work configuration: {error}"))?;
    if raw.len() > forge_work::work_config::MAX_CONFIG_BYTES {
        return Err("Work configuration is too large".to_string());
    }
    let value = forge_ci_common::strict_json::strict_parse(&raw)
        .map_err(|_| "Invalid work configuration".to_string())?;
    forge_work::work_config::parse_work_config(&value)
}

#[cfg(test)]
mod tests;
