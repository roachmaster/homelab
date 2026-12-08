//! Portal HTTP/1.1 routing adapter delegating loopback wire framing and worker-pool
//! serving to `forge-web-host`.

use crate::{
    service::{Command, Rejection},
    session::workspace,
    Host, HostError,
};
use forge_web_host::{
    dispatch::{parse_dispatch_head, DispatchConfig, DispatchHead, DISPATCH_PATH},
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
    "applications/forge-portal-web/resources/http_tables.yaml",
    "applications/forge-portal-web/templates/http_tables.tmpl",
    "applications/forge-portal-web/resources/http_tables.schema.yaml",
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

const TARGET_DESTINATIONS: &[&str] = &["ide.inspect", "ide.source"];

fn dispatch_config(host: &Host) -> DispatchConfig<'_> {
    DispatchConfig::new(&host.origin, host.config.limits.response_bytes)
        .with_target_destinations(TARGET_DESTINATIONS)
}

fn command(
    host: &Host,
    r: &Request,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Response, Rejection> {
    let config = dispatch_config(host);
    let DispatchHead {
        header,
        cookie,
        csrf,
        target,
        expiry,
    } = parse_dispatch_head(r, &config)?;
    let context = host.context(
        cookie,
        csrf,
        header.request_id().to_owned(),
        target,
        expiry,
        deadline,
    );
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err(Rejection::Unavailable);
    }
    let destination = header.route().destination();
    #[cfg(feature = "studio-mount")]
    if crate::relays::studio::is_destination(destination) {
        let (status, body) = host.studio_dispatch(&header, &r.body, &context)?;
        if body.len() > config.max_response_bytes {
            return Err(Rejection::Limit);
        }
        return Ok(Response::json(status, body.to_vec()));
    }
    if crate::relays::work::handles(destination) || crate::relays::usage::handles(destination) {
        let (status, body) = if crate::relays::work::handles(destination) {
            host.work_dispatch(&header, &r.body, &context)?
        } else {
            host.usage_dispatch(&header, &r.body, &context)?
        };
        if body.len() > config.max_response_bytes {
            return Err(Rejection::Limit);
        }
        return Ok(Response::json(status, body.to_vec()));
    }
    let payload: Command = serde_json::from_slice(&r.body).map_err(|_| Rejection::Invalid)?;
    let reply = host.dispatch(header, payload, &context)?;
    reply.into_response(config.max_response_bytes)
}

fn route(host: &Host, r: Request, stop: &AtomicBool, deadline: Instant) -> Response {
    if r.header("host") != Some(host.authority.as_str()) {
        return Response::error(400, "invalid_host");
    }
    if r.path == DISPATCH_PATH {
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
    assets.serve_request(&r)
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
            DISPATCH_PATH => RouteDecision::Serial {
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
