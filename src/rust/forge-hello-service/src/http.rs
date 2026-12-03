//! Bounded synchronous HTTP/1.1 server exposing `/hello`, `/healthz`, and `/readyz`.

use crate::config::HelloConfig;
use serde::Serialize;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 8 * 1024;
const ACCEPT_POLL_MS: u64 = 50;

#[derive(Serialize)]
struct HelloPayload<'a> {
    service: &'a str,
    version: &'a str,
    release_id: &'a str,
    status: &'a str,
}

#[derive(Serialize)]
struct ProbePayload<'a> {
    status: &'a str,
    service: &'a str,
}

/// Thread-safe control handle for an active [`HelloServer`].
#[derive(Clone)]
pub struct HelloServer {
    config: Arc<HelloConfig>,
    addr: SocketAddr,
    listener: Arc<TcpListener>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl HelloServer {
    /// Validate configuration and bind the TCP listener.
    pub fn bind(config: HelloConfig) -> Result<Self, String> {
        config.validate()?;
        let listener = TcpListener::bind(config.bind_addr)
            .map_err(|e| format!("bind {}: {e}", config.bind_addr))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?;
        Ok(Self {
            config: Arc::new(config),
            addr,
            listener: Arc::new(listener),
            ready: Arc::new(AtomicBool::new(true)),
            stop: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::SeqCst);
    }

    pub fn shutdown(&self) {
        self.ready.store(false, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub fn ready_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.ready)
    }

    /// Run the synchronous accept loop until [`Self::shutdown`] is invoked.
    pub fn serve_until_shutdown(&self) -> Result<(), String> {
        while !self.stop.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = handle_connection(
                        &mut stream,
                        &self.config,
                        self.ready.load(Ordering::SeqCst),
                    );
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(ACCEPT_POLL_MS));
                }
                Err(err) => {
                    return Err(format!("accept error: {err}"));
                }
            }
        }
        Ok(())
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn write_json(stream: &mut TcpStream, status: &str, body: &impl Serialize) -> std::io::Result<()> {
    let payload = serde_json::to_vec(body)?;
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()
}

fn handle_connection(
    stream: &mut TcpStream,
    config: &HelloConfig,
    ready: bool,
) -> std::io::Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    loop {
        if find_header_end(&buf).is_some() || buf.len() >= MAX_HEADER_BYTES {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return Ok(()),
        }
    }

    let raw = String::from_utf8_lossy(&buf);
    let first_line = raw.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let path = target.split('?').next().unwrap_or(target);

    if method != "GET" {
        return write_json(
            stream,
            "405 Method Not Allowed",
            &ProbePayload {
                status: "method_not_allowed",
                service: &config.service_name,
            },
        );
    }

    match path {
        "/hello" => write_json(
            stream,
            "200 OK",
            &HelloPayload {
                service: &config.service_name,
                version: &config.version,
                release_id: &config.release_id,
                status: "ok",
            },
        ),
        "/healthz" => write_json(
            stream,
            "200 OK",
            &ProbePayload {
                status: "alive",
                service: &config.service_name,
            },
        ),
        "/readyz" => {
            if ready {
                write_json(
                    stream,
                    "200 OK",
                    &ProbePayload {
                        status: "ready",
                        service: &config.service_name,
                    },
                )
            } else {
                write_json(
                    stream,
                    "503 Service Unavailable",
                    &ProbePayload {
                        status: "not_ready",
                        service: &config.service_name,
                    },
                )
            }
        }
        _ => write_json(
            stream,
            "404 Not Found",
            &ProbePayload {
                status: "not_found",
                service: &config.service_name,
            },
        ),
    }
}
