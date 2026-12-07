//! HTTP/1.1 header read and route dispatch for one accepted socket.

use crate::hello_service::config::HelloConfig;
use serde::Serialize;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 8 * 1024;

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

pub(super) fn handle_connection(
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
