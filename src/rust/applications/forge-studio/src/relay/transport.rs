//! Bounded synchronous loopback HTTP/1.1 transport `IoClient` for `StudioRelay`.
//!
//! Speaks the narrow `POST /v1/dispatch` contract directly over loopback
//! `std::net::TcpStream` with bearer authentication, deadline-bounded connect,
//! read and write timeouts, and strict `Content-Length` framing.

use forge_core::io_client::IoClient;
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// Maximum upstream HTTP response body accepted from the Studio control API.
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

const MAX_RESPONSE_HEADER_BYTES: usize = 16_384;

/// Bounded rejection categories returned by `StudioRelay` and its transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayRejection {
    Invalid,
    Denied,
    Limit,
    Unavailable,
}

/// Prepared upstream loopback dispatch request for `StudioRelay`.
#[derive(Clone, Debug)]
pub struct RelayTransportRequest {
    pub destination: &'static str,
    pub request_id: String,
    pub body: Vec<u8>,
    pub deadline: Instant,
}

/// Raw HTTP status and bounded response payload returned by the upstream Studio API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayTransportResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Production loopback HTTP/1.1 `IoClient` speaking bearer-authenticated `/v1/dispatch`.
#[derive(Clone)]
pub struct LoopbackHttpTransport {
    endpoint: SocketAddr,
    token: String,
}

impl fmt::Debug for LoopbackHttpTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoopbackHttpTransport")
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl LoopbackHttpTransport {
    pub fn new(endpoint: SocketAddr, token: String) -> Self {
        Self { endpoint, token }
    }

    pub fn endpoint(&self) -> SocketAddr {
        self.endpoint
    }
}

impl IoClient for LoopbackHttpTransport {
    type Request = RelayTransportRequest;
    type Response = RelayTransportResponse;
    type Error = RelayRejection;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if !valid_header_token(request.destination) || !valid_header_token(&request.request_id) {
            return Err(RelayRejection::Invalid);
        }
        let timeout = remaining_until(request.deadline)?;
        let mut stream = TcpStream::connect_timeout(&self.endpoint, timeout)
            .map_err(|_| RelayRejection::Unavailable)?;
        let _ = stream.set_nodelay(true);

        let head = format!(
            "POST /v1/dispatch HTTP/1.1\r\n\
             Host: {}\r\n\
             Authorization: Bearer {}\r\n\
             Content-Type: application/json\r\n\
             Forge-Destination: {}\r\n\
             Forge-Request-Id: {}\r\n\
             Forge-Envelope-Version: 1\r\n\
             Forge-Contract-Version: 1\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\r\n",
            self.endpoint,
            self.token,
            request.destination,
            request.request_id,
            request.body.len(),
        );
        write_all_with_deadline(&mut stream, head.as_bytes(), request.deadline)?;
        write_all_with_deadline(&mut stream, &request.body, request.deadline)?;
        stream.flush().map_err(|_| RelayRejection::Unavailable)?;

        read_http_response(&mut stream, request.deadline)
    }
}

fn valid_header_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
}

fn remaining_until(deadline: Instant) -> Result<Duration, RelayRejection> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(RelayRejection::Unavailable)?;
    if remaining.is_zero() {
        return Err(RelayRejection::Unavailable);
    }
    Ok(remaining)
}

fn write_all_with_deadline(
    stream: &mut TcpStream,
    mut data: &[u8],
    deadline: Instant,
) -> Result<(), RelayRejection> {
    while !data.is_empty() {
        let timeout = remaining_until(deadline)?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|_| RelayRejection::Unavailable)?;
        match stream.write(data) {
            Ok(0) => return Err(RelayRejection::Unavailable),
            Ok(written) => data = &data[written..],
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(RelayRejection::Unavailable),
        }
    }
    Ok(())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_status_line(line: &str) -> Result<u16, RelayRejection> {
    let rest = line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| line.strip_prefix("HTTP/1.0 "))
        .ok_or(RelayRejection::Unavailable)?;
    if rest.len() < 3 {
        return Err(RelayRejection::Unavailable);
    }
    let (code_str, tail) = rest.split_at(3);
    if !tail.is_empty() && !tail.starts_with(' ') {
        return Err(RelayRejection::Unavailable);
    }
    if !code_str.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(RelayRejection::Unavailable);
    }
    let status: u16 = code_str.parse().map_err(|_| RelayRejection::Unavailable)?;
    if !(100..=599).contains(&status) {
        return Err(RelayRejection::Unavailable);
    }
    Ok(status)
}

fn parse_response_head(head_bytes: &[u8]) -> Result<(u16, Option<usize>), RelayRejection> {
    let head = std::str::from_utf8(head_bytes).map_err(|_| RelayRejection::Unavailable)?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or(RelayRejection::Unavailable)?;
    let status = parse_status_line(status_line)?;
    let mut content_length: Option<usize> = None;

    for line in lines {
        let (name, value) = line.split_once(':').ok_or(RelayRejection::Unavailable)?;
        if name.is_empty() || name.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Err(RelayRejection::Unavailable);
        }
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(RelayRejection::Unavailable);
        }
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some()
                || value.is_empty()
                || !value.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(RelayRejection::Unavailable);
            }
            let parsed: usize = value.parse().map_err(|_| RelayRejection::Unavailable)?;
            if parsed > MAX_RESPONSE_BYTES {
                return Err(RelayRejection::Unavailable);
            }
            content_length = Some(parsed);
        }
    }

    Ok((status, content_length))
}

fn read_http_response(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Result<RelayTransportResponse, RelayRejection> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = find_header_end(&raw) {
            if pos > MAX_RESPONSE_HEADER_BYTES {
                return Err(RelayRejection::Unavailable);
            }
            break pos;
        }
        if raw.len() > MAX_RESPONSE_HEADER_BYTES {
            return Err(RelayRejection::Unavailable);
        }
        let timeout = remaining_until(deadline)?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|_| RelayRejection::Unavailable)?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(RelayRejection::Unavailable),
            Ok(count) => raw.extend_from_slice(&chunk[..count]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(RelayRejection::Unavailable),
        }
    };

    let (status, content_length) = parse_response_head(&raw[..head_end])?;
    let mut body = raw[head_end + 4..].to_vec();

    match content_length {
        Some(expected) => {
            if body.len() > expected {
                return Err(RelayRejection::Unavailable);
            }
            while body.len() < expected {
                let timeout = remaining_until(deadline)?;
                stream
                    .set_read_timeout(Some(timeout))
                    .map_err(|_| RelayRejection::Unavailable)?;
                let want = (expected - body.len()).min(chunk.len());
                match stream.read(&mut chunk[..want]) {
                    Ok(0) => return Err(RelayRejection::Unavailable),
                    Ok(count) => body.extend_from_slice(&chunk[..count]),
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => return Err(RelayRejection::Unavailable),
                }
            }
        }
        None => {
            if body.len() > MAX_RESPONSE_BYTES {
                return Err(RelayRejection::Unavailable);
            }
            loop {
                let timeout = remaining_until(deadline)?;
                stream
                    .set_read_timeout(Some(timeout))
                    .map_err(|_| RelayRejection::Unavailable)?;
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(count) => {
                        if body.len().saturating_add(count) > MAX_RESPONSE_BYTES {
                            return Err(RelayRejection::Unavailable);
                        }
                        body.extend_from_slice(&chunk[..count]);
                    }
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => return Err(RelayRejection::Unavailable),
                }
            }
        }
    }

    Ok(RelayTransportResponse { status, body })
}
