mod client;

pub use client::HttpsClient;

use crate::{
    assembly::{CertificateIdentity, Limits},
    gateway::{GatewayCodec, GatewayLimits, NodeCodec, ServeOutcome, VerifiedContext},
    wire,
};
use forge_remote::{now_unix_ms, Authorize, Destination, RemoteError};
use http_body_util::{BodyExt, Full};
use hyper::{
    body::{Bytes, Incoming},
    server::conn::http1 as server_http1,
    service::service_fn,
    Request, Response, StatusCode,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    cell::Cell,
    convert::Infallible,
    net::{SocketAddr, TcpListener},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{runtime::Runtime, time::timeout};
use tokio_rustls::TlsAcceptor;

const PATH: &str = "/forge/v1/dispatch";
const MAX_HTTP_HEADERS: usize = 16;
const MAX_HTTP_BUFFER: usize = 8192;
const MEDIA: &str = "application/json";

struct Busy<'a>(&'a Cell<bool>);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
fn remaining(expires: u64, limit: Duration) -> Result<Duration, RemoteError> {
    let left = expires
        .checked_sub(now_unix_ms()?)
        .filter(|v| *v > 0)
        .ok_or(RemoteError::Deadline {
            may_have_executed: false,
        })?;
    Ok(Duration::from_millis(left).min(limit))
}
pub(crate) fn check_completed_deadline(deadline: Instant, expires: u64) -> Result<(), RemoteError> {
    if Instant::now() >= deadline || now_unix_ms()? >= expires {
        return Err(RemoteError::Deadline {
            may_have_executed: true,
        });
    }
    Ok(())
}
async fn bounded_body(mut body: Incoming, limit: usize) -> Result<Vec<u8>, RemoteError> {
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| RemoteError::InvalidResponse)?;
        if let Some(data) = frame.data_ref() {
            if data.len() > limit.saturating_sub(bytes.len()) {
                return Err(RemoteError::Limit);
            }
            bytes.extend_from_slice(data);
        } else {
            return Err(RemoteError::InvalidResponse);
        }
    }
    Ok(bytes)
}

/// One loopback listening socket and one private current-thread runtime. Calls
/// are sequential; no thread or task is spawned for accepted connections. Drop
/// closes the listener. There is no persistent background daemon or hidden retry.
pub struct HttpsServer {
    listener: TcpListener,
    tls: Arc<rustls::ServerConfig>,
    identities: Vec<CertificateIdentity>,
    limits: Limits,
    runtime: Option<Runtime>,
    busy: Cell<bool>,
}
impl HttpsServer {
    pub(crate) fn new(
        listener: TcpListener,
        tls: Arc<rustls::ServerConfig>,
        identities: Vec<CertificateIdentity>,
        limits: Limits,
        runtime: Runtime,
    ) -> Self {
        Self {
            listener,
            tls,
            identities,
            limits,
            runtime: Some(runtime),
            busy: Cell::new(false),
        }
    }
    pub fn local_addr(&self) -> Result<SocketAddr, RemoteError> {
        self.listener
            .local_addr()
            .map_err(|_| RemoteError::Unavailable)
    }
    /// Accept and service at most one connection, with one HTTP request. The total
    /// timeout includes waiting for accept, TLS, HTTP headers/body and response.
    /// Trusted synchronous policy/observation callbacks are not preemptible: they
    /// must be bounded. Calling from an async runtime is rejected, not nested.
    pub fn serve_one<A: Authorize>(
        &self,
        destination: &Destination<'_, A>,
    ) -> Result<(), RemoteError> {
        let limits = GatewayLimits {
            max_request_bytes: self.limits.max_body_bytes,
            max_response_bytes: self.limits.max_body_bytes,
            connection_timeout: self.limits.connection_timeout,
            accept_poll: self.limits.connection_timeout,
        };
        self.serve_gateway(
            &NodeCodec,
            &|call, ctx| destination.dispatch_verified_before(call, ctx.subject(), ctx.deadline()),
            limits,
            false,
        )
        .map(|_| ())
    }

    pub(crate) fn serve_gateway<C, F>(
        &self,
        codec: &C,
        dispatch: &F,
        limits: GatewayLimits,
        idle_ok: bool,
    ) -> Result<ServeOutcome, RemoteError>
    where
        C: GatewayCodec,
        F: Fn(C::Request, &VerifiedContext) -> Result<C::Response, RemoteError>,
    {
        if tokio::runtime::Handle::try_current().is_ok() || self.busy.replace(true) {
            return Err(RemoteError::Unavailable);
        }
        let _guard = Busy(&self.busy);
        let listener = self
            .listener
            .try_clone()
            .map_err(|_| RemoteError::Unavailable)?;
        let start = Instant::now();
        self.runtime
            .as_ref()
            .expect("owned runtime")
            .block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener)
                    .map_err(|_| RemoteError::Unavailable)?;
                let (socket, _) = match timeout(limits.accept_poll, listener.accept()).await {
                    Err(_) if idle_ok => return Ok(ServeOutcome::Idle),
                    Err(_) => {
                        return Err(RemoteError::Deadline {
                            may_have_executed: false,
                        })
                    }
                    Ok(Err(_)) => {
                        return Err(RemoteError::Transport {
                            may_have_executed: false,
                        })
                    }
                    Ok(Ok(pair)) => pair,
                };
                let duration = if idle_ok {
                    limits.connection_timeout
                } else {
                    limits
                        .connection_timeout
                        .checked_sub(start.elapsed())
                        .ok_or(RemoteError::Deadline {
                            may_have_executed: false,
                        })?
                };
                let deadline = Instant::now()
                    .checked_add(duration)
                    .ok_or(RemoteError::InvalidRequest)?;
                let invoked = Cell::new(false);
                timeout(duration, async {
                    let stream = TlsAcceptor::from(Arc::clone(&self.tls))
                        .accept(socket)
                        .await
                        .map_err(|_| RemoteError::Unauthenticated)?;
                    let leaf = stream
                        .get_ref()
                        .1
                        .peer_certificates()
                        .and_then(|certs| certs.first())
                        .ok_or(RemoteError::Unauthenticated)?;
                    let subject = self
                        .identities
                        .iter()
                        .find(|entry| entry.certificate_der.as_slice() == leaf.as_ref())
                        .map(|entry| entry.subject.clone())
                        .ok_or(RemoteError::Unauthenticated)?;
                    let context = VerifiedContext::new(subject, deadline);
                    let served = Cell::new(false);
                    let service = service_fn(|request| async {
                        let (status, allow, result) = if served.replace(true) {
                            (
                                StatusCode::BAD_REQUEST,
                                false,
                                Err(RemoteError::InvalidRequest),
                            )
                        } else if request.uri().path() != PATH || request.uri().query().is_some() {
                            (
                                StatusCode::NOT_FOUND,
                                false,
                                Err(RemoteError::InvalidRequest),
                            )
                        } else if request.method() != hyper::Method::POST {
                            (
                                StatusCode::METHOD_NOT_ALLOWED,
                                true,
                                Err(RemoteError::InvalidRequest),
                            )
                        } else {
                            (
                                StatusCode::OK,
                                false,
                                handle(request, codec, dispatch, &context, limits, &invoked).await,
                            )
                        };
                        let bytes = match codec.encode(result, limits.max_response_bytes) {
                            Ok(bytes) if bytes.len() <= limits.max_response_bytes => bytes,
                            Ok(_) => wire::encode_reply_bounded(
                                Err(RemoteError::Limit),
                                limits.max_response_bytes,
                            )
                            .expect("bounded fault"),
                            Err(error) => {
                                wire::encode_reply_bounded(Err(error), limits.max_response_bytes)
                                    .expect("bounded fault")
                            }
                        };
                        let mut response = Response::builder()
                            .status(status)
                            .header("content-type", MEDIA)
                            .header("connection", "close");
                        if allow {
                            response = response.header("allow", "POST");
                        }
                        Ok::<_, Infallible>(
                            response
                                .body(Full::new(Bytes::from(bytes)))
                                .expect("static response headers"),
                        )
                    });
                    server_http1::Builder::new()
                        .keep_alive(false)
                        .max_headers(MAX_HTTP_HEADERS)
                        .max_buf_size(MAX_HTTP_BUFFER)
                        .timer(TokioTimer::new())
                        .header_read_timeout(limits.connection_timeout)
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                        .map_err(|_| RemoteError::Transport {
                            may_have_executed: invoked.get(),
                        })?;
                    Ok(ServeOutcome::Handled)
                })
                .await
                .unwrap_or_else(|_| {
                    Err(RemoteError::Deadline {
                        may_have_executed: invoked.get(),
                    })
                })
            })
    }
}
async fn handle<C, F>(
    request: Request<Incoming>,
    codec: &C,
    dispatch: &F,
    context: &VerifiedContext,
    limits: GatewayLimits,
    invoked: &Cell<bool>,
) -> Result<C::Response, RemoteError>
where
    C: GatewayCodec,
    F: Fn(C::Request, &VerifiedContext) -> Result<C::Response, RemoteError>,
{
    if request.headers().get_all("content-type").iter().count() != 1
        || request
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            != Some(MEDIA)
    {
        return Err(RemoteError::InvalidRequest);
    }
    let metadata = wire::decode_headers(request.headers())?;
    let expiry = metadata.expires_unix_ms;
    let body_budget = remaining(expiry, limits.connection_timeout)?;
    if let Some(size) = request.headers().get("content-length") {
        if size
            .to_str()
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .is_none_or(|n| n > limits.max_request_bytes)
        {
            return Err(RemoteError::Limit);
        }
    }
    let bytes = tokio::time::timeout(
        body_budget,
        bounded_body(request.into_body(), limits.max_request_bytes),
    )
    .await
    .map_err(|_| RemoteError::Deadline {
        may_have_executed: false,
    })?
    .map_err(|e| {
        if e == RemoteError::InvalidResponse {
            RemoteError::InvalidRequest
        } else {
            e
        }
    })?;
    remaining(expiry, limits.connection_timeout)?;
    let call = codec.decode(metadata, &bytes)?;
    remaining(expiry, limits.connection_timeout)?;
    if Instant::now() >= context.deadline() {
        return Err(RemoteError::Deadline {
            may_have_executed: false,
        });
    }
    invoked.set(true);
    let result = dispatch(call, context);
    // A synchronous callback cannot be preempted. Reject a late result, never
    // pretend the work was canceled or retry it behind the caller's back.
    if (Instant::now() >= context.deadline() || now_unix_ms()? >= expiry)
        && !matches!(result, Err(RemoteError::Deadline { .. }))
    {
        return Err(RemoteError::Deadline {
            may_have_executed: true,
        });
    }
    result
}

// No spawned/background work survives a call. Nonblocking shutdown also makes
// dropping an idle adapter from an async host safe; invoking it there is rejected.
impl Drop for HttpsServer {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
#[path = "transport_test.rs"]
mod tests;
