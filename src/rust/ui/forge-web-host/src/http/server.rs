//! Loopback HTTP/1.1 single-step accept and multi-reader / single-owner worker pool.
//!
//! Static reader workers hold only immutable configuration and the loopback listener.
//! The bounded handoff channel retains one owner on the calling thread for serial
//! session transitions and remote calls.

use super::wire::{
    browser_admitted, complete_request, read_head, write_response_with_csp, Incoming, Rejection,
    Request, Response, DEFAULT_CSP,
};
use std::{
    error::Error,
    fmt, io,
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

const READERS: usize = 4;
const PENDING: usize = 8;
const POLL: Duration = Duration::from_millis(10);

/// Result of a single non-blocking loopback accept step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServeOutcome {
    Idle,
    Served,
    Stopped,
}

/// Transport or worker-pool error from the loopback HTTP server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServeError {
    Io(io::ErrorKind),
    WorkerPanicked,
}

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "loopback HTTP I/O failed: {kind:?}"),
            Self::WorkerPanicked => f.write_str("loopback HTTP reader worker panicked"),
        }
    }
}

impl Error for ServeError {}

impl From<io::Error> for ServeError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}

/// Routing decision made on a reader thread after parsing a request head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteDecision {
    /// Complete the body up to `body_limit` and respond concurrently on the reader thread.
    Concurrent,
    /// Hand off the connection to the single-owner loop after optional pre-queue checks.
    Serial {
        /// When `Some`, reject non-matching HTTP methods with `405 Method Not Allowed`.
        require_method: Option<&'static str>,
        /// When `Some`, reject `Content-Length > max` with `413 Content Too Large` before queuing.
        max_body_bytes: Option<usize>,
    },
}

/// Immutable loopback server configuration shared across reader threads.
pub struct ServerConfig<'a> {
    pub listener: &'a TcpListener,
    pub authority: &'a str,
    pub access: Option<&'a forge_clients::access::AccessVerifier>,
    pub body_limit: usize,
    pub timeout: Duration,
    pub csp: &'a str,
}

impl<'a> ServerConfig<'a> {
    pub fn new(
        listener: &'a TcpListener,
        authority: &'a str,
        access: Option<&'a forge_clients::access::AccessVerifier>,
        body_limit: usize,
        timeout: Duration,
    ) -> Self {
        Self {
            listener,
            authority,
            access,
            body_limit,
            timeout,
            csp: DEFAULT_CSP,
        }
    }
}

/// Accept and serve at most one loopback connection synchronously on the calling thread.
pub fn serve_next<F>(
    config: &ServerConfig<'_>,
    stop: &AtomicBool,
    mut handle_incoming: F,
) -> Result<ServeOutcome, ServeError>
where
    F: FnMut(&mut TcpStream, Incoming, Instant) -> Response,
{
    if stop.load(Ordering::Acquire) {
        return Ok(ServeOutcome::Stopped);
    }
    let (mut stream, peer) = match config.listener.accept() {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(ServeOutcome::Idle),
        Err(e) => return Err(e.into()),
    };
    if !peer.ip().is_loopback() {
        return Ok(ServeOutcome::Served);
    }
    stream.set_nonblocking(false)?;
    let deadline = Instant::now() + config.timeout;
    let response = match read_head(&mut stream, deadline, stop) {
        Ok(incoming) if !browser_admitted(config.access, &incoming.request) => {
            Response::error(403, "ingress_identity_required")
        }
        Ok(incoming) => handle_incoming(&mut stream, incoming, deadline),
        Err(e) => Response::rejected(e),
    };
    // A disconnected browser abandons its wait. A remote operation can still finish.
    let _ = write_response_with_csp(&mut stream, response, config.csp, deadline);
    Ok(ServeOutcome::Served)
}

struct Pending {
    stream: TcpStream,
    incoming: Incoming,
    deadline: Instant,
}

struct Reader<'a, 'c, C, S> {
    config: &'a ServerConfig<'c>,
    stop: &'a AtomicBool,
    classify: &'a C,
    handle_concurrent: &'a S,
}

impl<C, S> Reader<'_, '_, C, S>
where
    C: Fn(&Incoming) -> RouteDecision + Sync,
    S: Fn(Request) -> Response + Sync,
{
    fn run(&self, tx: SyncSender<Pending>, closing: &AtomicBool) -> io::Result<()> {
        while !closing.load(Ordering::Acquire) && !self.stop.load(Ordering::Acquire) {
            let (mut stream, peer) = match self.config.listener.accept() {
                Ok(socket) => socket,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::park_timeout(POLL);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if !peer.ip().is_loopback() || stream.set_nonblocking(false).is_err() {
                continue;
            }
            let deadline = Instant::now() + self.config.timeout;
            let response = match read_head(&mut stream, deadline, self.stop) {
                Err(e) => Response::rejected(e),
                Ok(head)
                    if head.request.header("host") != Some(self.config.authority) =>
                {
                    Response::error(400, "invalid_host")
                }
                Ok(head) if !browser_admitted(self.config.access, &head.request) => {
                    Response::error(403, "ingress_identity_required")
                }
                Ok(head) => match (self.classify)(&head) {
                    RouteDecision::Serial {
                        require_method,
                        max_body_bytes,
                    } => {
                        if let Some(method) = require_method {
                            if head.request.method != method {
                                let _ = write_response_with_csp(
                                    &mut stream,
                                    Response::method_not_allowed(method),
                                    self.config.csp,
                                    deadline,
                                );
                                continue;
                            }
                        }
                        if let Some(max) = max_body_bytes {
                            if head.length > max {
                                let _ = write_response_with_csp(
                                    &mut stream,
                                    Response::rejected(Rejection::Limit),
                                    self.config.csp,
                                    deadline,
                                );
                                continue;
                            }
                        }
                        match tx.try_send(Pending {
                            stream,
                            incoming: head,
                            deadline,
                        }) {
                            Ok(()) => continue,
                            Err(TrySendError::Disconnected(_)) => return Ok(()),
                            Err(TrySendError::Full(mut pending)) => {
                                let _ = write_response_with_csp(
                                    &mut pending.stream,
                                    Response::rejected(Rejection::Unavailable),
                                    self.config.csp,
                                    deadline,
                                );
                                continue;
                            }
                        }
                    }
                    RouteDecision::Concurrent => {
                        match complete_request(
                            &mut stream,
                            head,
                            self.config.body_limit,
                            deadline,
                            self.stop,
                        ) {
                            Ok(request) => (self.handle_concurrent)(request),
                            Err(e) => Response::rejected(e),
                        }
                    }
                },
            };
            let _ = write_response_with_csp(&mut stream, response, self.config.csp, deadline);
        }
        Ok(())
    }
}

/// Serve loopback connections until `stop` is raised.
///
/// Reader threads classify each request head and handle [`RouteDecision::Concurrent`]
/// traffic directly, while [`RouteDecision::Serial`] connections are handed off over
/// a bounded channel to the calling owner thread.
pub fn serve<C, S, O>(
    config: &ServerConfig<'_>,
    stop: &AtomicBool,
    classify: C,
    handle_concurrent: S,
    mut handle_serial: O,
) -> Result<(), ServeError>
where
    C: Fn(&Incoming) -> RouteDecision + Sync,
    S: Fn(Request) -> Response + Sync,
    O: FnMut(&mut TcpStream, Incoming, Instant) -> Response,
{
    let reader = Reader {
        config,
        stop,
        classify: &classify,
        handle_concurrent: &handle_concurrent,
    };
    let closing = AtomicBool::new(false);
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(PENDING);
        let mut workers = Vec::new();
        for _ in 0..READERS {
            let (reader, closing, tx) = (&reader, &closing, tx.clone());
            workers.push(scope.spawn(move || {
                let result = reader.run(tx, closing);
                if result.is_err() {
                    closing.store(true, Ordering::Release);
                }
                result
            }));
        }
        drop(tx);
        while !stop.load(Ordering::Acquire) && !closing.load(Ordering::Acquire) {
            match rx.recv_timeout(POLL) {
                Ok(mut pending) => {
                    if refuse_expired_with_csp(&mut pending.stream, pending.deadline, config.csp) {
                        continue;
                    }
                    let response =
                        handle_serial(&mut pending.stream, pending.incoming, pending.deadline);
                    let _ = write_response_with_csp(
                        &mut pending.stream,
                        response,
                        config.csp,
                        pending.deadline,
                    );
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        closing.store(true, Ordering::Release);
        drop(rx);
        for worker in workers {
            worker.join().map_err(|_| ServeError::WorkerPanicked)??;
        }
        Ok(())
    })
}

/// Only the fixed refusal gets a fresh write budget. Expired work never reaches dispatch.
pub fn refuse_expired(socket: &mut TcpStream, deadline: Instant) -> bool {
    refuse_expired_with_csp(socket, deadline, DEFAULT_CSP)
}

/// Like [`refuse_expired`], using an explicit Content-Security-Policy header value.
pub fn refuse_expired_with_csp(socket: &mut TcpStream, deadline: Instant, csp: &str) -> bool {
    if Instant::now() < deadline {
        return false;
    }
    let _ = write_response_with_csp(
        socket,
        Response::rejected(Rejection::Unavailable),
        csp,
        Instant::now() + Duration::from_millis(100),
    );
    true
}
