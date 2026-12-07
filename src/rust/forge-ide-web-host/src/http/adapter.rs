//! Portal HTTP/1.1 routing adapter delegating loopback wire framing and worker-pool
//! serving to `forge-web-host`.

use crate::{
    service::{Command, Rejection},
    session::workspace,
    Host, HostError,
};
use forge_core::ingress::{Header, RouteKey};
use forge_web_host::{
    http::{
        complete_request, Incoming, LimitedBytes, Request, Response, RouteDecision, ServeOutcome,
        ServerConfig,
    },
    session::{DEFAULT_COOKIE_NAME, DEFAULT_CSRF_HEADER},
};
use std::{
    net::TcpStream,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

forge_macros::render_template!(
    "forge-ide-web-host/resources/http_tables.yaml",
    "forge-ide-web-host/templates/http_tables.tmpl",
    "forge-ide-web-host/resources/http_tables.schema.yaml",
);

fn authorize_workspace(host: &Host, r: &Request) -> Result<(), Rejection> {
    if r.required_header("host")? != host.authority
        || r.required_header("origin")? != host.origin
        || r.required_header("content-type")? != "application/json"
    {
        return Err(Rejection::Invalid);
    }
    if !host.workspace_authorized(
        r.cookie(DEFAULT_COOKIE_NAME)?,
        r.header(DEFAULT_CSRF_HEADER),
    ) {
        return Err(Rejection::Denied);
    }
    Ok(())
}

fn command(
    host: &Host,
    r: &Request,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Response, Rejection> {
    if r.required_header("origin")? != host.origin
        || r.required_header("content-type")? != "application/json"
        || r.required_header("forge-envelope-version")? != "1"
        || r.required_header("forge-contract-version")? != "1"
    {
        return Err(Rejection::Invalid);
    }
    let allowed = ALLOWED_FORGE_HEADERS;
    if r.headers
        .keys()
        .any(|k| k.starts_with("forge-") && !allowed.contains(&k.as_str()))
    {
        return Err(Rejection::Invalid);
    }
    let destination = r.required_header("forge-destination")?;
    let request_id = r.required_header("forge-request-id")?;
    let header = Header::new(
        RouteKey::new(destination, 1).map_err(|_| Rejection::Invalid)?,
        request_id,
    )
    .map_err(|_| Rejection::Invalid)?;
    let (target, expiry) = if matches!(destination, "ide.inspect" | "ide.source") {
        (
            Some((
                r.required_header("forge-target-node")?.to_owned(),
                r.required_header("forge-target-incarnation")?.to_owned(),
            )),
            Some(r.canonical_number("forge-expires-unix-ms")?),
        )
    } else {
        if TARGET_ONLY_HEADERS
            .iter()
            .any(|k| r.headers.contains_key(*k))
        {
            return Err(Rejection::Invalid);
        }
        (None, None)
    };
    let context = host.context(
        r.cookie(DEFAULT_COOKIE_NAME)?,
        r.header(DEFAULT_CSRF_HEADER),
        request_id.into(),
        target,
        expiry,
        deadline,
    );
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err(Rejection::Unavailable);
    }
    if crate::relays::studio::is_destination(destination)
        || crate::relays::work::handles(destination)
        || crate::relays::usage::handles(destination)
    {
        let (status, body) = if crate::relays::studio::is_destination(destination) {
            host.studio_dispatch(&header, &r.body, &context)?
        } else if crate::relays::work::handles(destination) {
            host.work_dispatch(&header, &r.body, &context)?
        } else {
            host.usage_dispatch(&header, &r.body, &context)?
        };
        if body.len() > host.config.limits.response_bytes {
            return Err(Rejection::Limit);
        }
        return Ok(Response::json(status, body.to_vec()));
    }
    let payload: Command = serde_json::from_slice(&r.body).map_err(|_| Rejection::Invalid)?;
    let reply = host.dispatch(header, payload, &context)?;
    let mut bytes = LimitedBytes::new(host.config.limits.response_bytes);
    serde_json::to_writer(&mut bytes, &reply).map_err(|_| Rejection::Limit)?;
    let mut response = Response::json(200, bytes.into_bytes());
    response.cookie = reply.cookie;
    Ok(response)
}

fn route(host: &Host, r: Request, stop: &AtomicBool, deadline: Instant) -> Response {
    if r.header("host") != Some(host.authority.as_str()) {
        return Response::error(400, "invalid_host");
    }
    if r.path == "/forge/v1/dispatch" {
        if r.method != "POST" {
            return Response::post_required();
        }
        return command(host, &r, stop, deadline).unwrap_or_else(Response::rejected);
    }
    if r.path == workspace::PATH {
        if r.method != "POST" {
            return Response::post_required();
        }
        return workspace_command(host, &r, stop, deadline).unwrap_or_else(Response::rejected);
    }
    asset_response(host.assets(), r)
}

fn asset_response(assets: &crate::assets::Assets, r: Request) -> Response {
    if !r.body.is_empty() {
        return Response::error(400, "unexpected_body");
    }
    if r.is_readiness() {
        return Response::readiness_ok();
    }
    if AGENTS_REDIRECT_PATHS.contains(&r.path.as_str()) {
        if !matches!(r.method.as_str(), "GET" | "HEAD") {
            return Response::method_not_allowed("GET, HEAD");
        }
        return Response::redirect("/#agents", r.method == "HEAD");
    }
    let asset = assets
        .get(&r.path)
        .map(|(mime, body)| (mime, body.to_vec()))
        .or_else(|| {
            assets
                .archived_level(&r.path)
                .map(|body| ("application/json", body))
        });
    if let Some((mime, body)) = asset {
        if r.method != "GET" && r.method != "HEAD" {
            return Response::method_not_allowed("GET, HEAD");
        }
        Response {
            status: 200,
            mime,
            body,
            cookie: None,
            allow: None,
            location: None,
            head: r.method == "HEAD",
        }
    } else if r.is_stale_document_navigation(RESERVED_PREFIXES) {
        Response::redirect("/", r.method == "HEAD")
    } else {
        Response::error(404, "not_found")
    }
}

fn workspace_command(
    host: &Host,
    r: &Request,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Response, Rejection> {
    authorize_workspace(host, r)?;
    let request = serde_json::from_slice(&r.body).map_err(|_| Rejection::Invalid)?;
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err(Rejection::Unavailable);
    }
    let reply = host.workspace(request, deadline)?;
    let mut output = LimitedBytes::new(workspace::MAX_BYTES);
    serde_json::to_writer(&mut output, &reply).map_err(|_| Rejection::Limit)?;
    Ok(Response::json(200, output.into_bytes()))
}

fn serve_incoming(
    host: &Host,
    stream: &mut TcpStream,
    incoming: Incoming,
    deadline: Instant,
    stop: &AtomicBool,
) -> Response {
    let request = &incoming.request;
    let max = if request.path == workspace::PATH && request.method == "POST" {
        if let Err(error) = authorize_workspace(host, request) {
            return Response::rejected(error);
        }
        workspace::MAX_BYTES
    } else {
        host.config.limits.request_bytes
    };
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Response::rejected(Rejection::Unavailable);
    }
    match complete_request(stream, incoming, max, deadline, stop) {
        Ok(request) => route(host, request, stop, deadline),
        Err(error) => Response::rejected(error),
    }
}

fn server_config(host: &Host) -> ServerConfig<'_> {
    ServerConfig::new(
        &host.listener,
        &host.authority,
        host.config.access.as_ref(),
        host.config.limits.request_bytes,
        host.config.limits.request_timeout,
    )
}

pub(crate) fn serve_next(host: &Host, stop: &AtomicBool) -> Result<ServeOutcome, HostError> {
    let config = server_config(host);
    forge_web_host::http::serve_next(&config, stop, |stream, incoming, deadline| {
        serve_incoming(host, stream, incoming, deadline, stop)
    })
    .map_err(HostError::from)
}

pub(crate) fn serve(host: &Host, stop: &AtomicBool) -> Result<(), HostError> {
    let config = server_config(host);
    let assets = host.assets();
    let body_limit = host.config.limits.request_bytes;
    forge_web_host::http::serve(
        &config,
        stop,
        |head| match head.request.path.as_str() {
            "/forge/v1/dispatch" => RouteDecision::Serial {
                require_method: Some("POST"),
                max_body_bytes: Some(body_limit),
            },
            workspace::PATH => RouteDecision::Serial {
                require_method: Some("POST"),
                max_body_bytes: None,
            },
            _ => RouteDecision::Concurrent,
        },
        |request| asset_response(assets, request),
        |stream, incoming, deadline| serve_incoming(host, stream, incoming, deadline, stop),
    )
    .map_err(HostError::from)
}
