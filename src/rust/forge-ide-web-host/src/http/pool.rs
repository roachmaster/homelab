//! Static workers hold only immutable assets and the loopback listener.
//! The bounded handoff retains one owner for browser sessions and remote calls.
use super::{
    asset_response, complete_request, read_head, serve_incoming, workspace, write_response, Host,
    HostError, Incoming, Rejection, Response,
};
use crate::assets::Assets;
use std::{
    io,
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

struct Pending {
    stream: TcpStream,
    incoming: Incoming,
    deadline: Instant,
}

struct Reader<'a> {
    access: Option<&'a forge_clients::access::AccessVerifier>,
    listener: &'a TcpListener,
    authority: &'a str,
    assets: &'a Assets,
    body_limit: usize,
    timeout: Duration,
    stop: &'a AtomicBool,
}

impl Reader<'_> {
    fn run(&self, tx: SyncSender<Pending>, closing: &AtomicBool) -> io::Result<()> {
        while !closing.load(Ordering::Acquire) && !self.stop.load(Ordering::Acquire) {
            let (mut stream, peer) = match self.listener.accept() {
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
            let deadline = Instant::now() + self.timeout;
            let response = match read_head(&mut stream, deadline, self.stop) {
                Err(e) => Response::rejected(e),
                Ok(head)
                    if head.request.headers.get("host").map(String::as_str)
                        != Some(self.authority) =>
                {
                    Response::error(400, "invalid_host")
                }
                Ok(head) if !super::browser_admitted(self.access, &head.request) => {
                    Response::error(403, "ingress_identity_required")
                }
                Ok(head)
                    if matches!(
                        head.request.path.as_str(),
                        "/forge/v1/dispatch" | workspace::PATH
                    ) =>
                {
                    if head.request.method != "POST" {
                        let _ = write_response(&mut stream, Response::post_required(), deadline);
                        continue;
                    }
                    if head.request.path != workspace::PATH && head.length > self.body_limit {
                        let _ = write_response(
                            &mut stream,
                            Response::rejected(Rejection::Limit),
                            deadline,
                        );
                        continue;
                    }
                    match tx.try_send(Pending {
                        stream,
                        incoming: head,
                        deadline,
                    }) {
                        Ok(()) => continue,
                        Err(TrySendError::Disconnected(_)) => return Ok(()),
                        Err(TrySendError::Full(mut pending)) => {
                            let _ = write_response(
                                &mut pending.stream,
                                Response::rejected(Rejection::Unavailable),
                                deadline,
                            );
                            continue;
                        }
                    }
                }
                Ok(head) => {
                    match complete_request(&mut stream, head, self.body_limit, deadline, self.stop)
                    {
                        Ok(r) => asset_response(self.assets, r),
                        Err(e) => Response::rejected(e),
                    }
                }
            };
            let _ = write_response(&mut stream, response, deadline);
        }
        Ok(())
    }
}

pub(crate) fn serve(host: &Host, stop: &AtomicBool) -> Result<(), HostError> {
    let reader = Reader {
        access: host.config.access.as_ref(),
        listener: &host.listener,
        authority: &host.authority,
        assets: host.assets(),
        body_limit: host.config.limits.request_bytes,
        timeout: host.config.limits.request_timeout,
        stop,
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
                    if refuse_expired(&mut pending.stream, pending.deadline) {
                        continue;
                    }
                    let response = serve_incoming(
                        host,
                        &mut pending.stream,
                        pending.incoming,
                        pending.deadline,
                        stop,
                    );
                    let _ = write_response(&mut pending.stream, response, pending.deadline);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        closing.store(true, Ordering::Release);
        drop(rx);
        for worker in workers {
            worker.join().map_err(|_| HostError::Assembly)??;
        }
        Ok(())
    })
}

/// Only the fixed refusal gets a fresh write budget. Expired work never reaches dispatch.
fn refuse_expired(socket: &mut TcpStream, deadline: Instant) -> bool {
    if Instant::now() < deadline {
        return false;
    }
    let _ = write_response(
        socket,
        Response::rejected(Rejection::Unavailable),
        Instant::now() + Duration::from_millis(100),
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    #[test]
    fn expired_queue_item_receives_a_complete_refusal_without_extending_its_work_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut browser = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        assert!(!refuse_expired(
            &mut peer,
            Instant::now() + Duration::from_secs(10)
        ));
        assert!(refuse_expired(
            &mut peer,
            Instant::now() - Duration::from_secs(1)
        ));
        drop(peer);
        let mut body = String::new();
        browser.read_to_string(&mut body).unwrap();
        assert!(body.starts_with("HTTP/1.1 503") && body.ends_with(r#"{"error":"unavailable"}"#));
        assert_eq!(body.matches("HTTP/1.1").count(), 1);
    }
}
