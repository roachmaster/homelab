//! Shared loopback client for the real HTTP connection handler.
use super::{handle_connection, McpApp};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

pub(super) struct Reply {
    pub(super) status: u16,
    pub(super) head: String,
    pub(super) body: Value,
}

pub(super) fn transact(app: Arc<McpApp>, requests: &[String]) -> Vec<Reply> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (server, _) = listener.accept().unwrap();
    let worker = std::thread::spawn(move || handle_connection(server, app));
    for request in requests {
        client.write_all(request.as_bytes()).unwrap();
    }
    client.shutdown(Shutdown::Write).unwrap();
    let mut bytes = Vec::new();
    client.read_to_end(&mut bytes).unwrap();
    worker.join().unwrap();
    let mut bytes = bytes.as_slice();
    let mut replies = Vec::new();
    while !bytes.is_empty() {
        let end = bytes
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap();
        let head = std::str::from_utf8(&bytes[..end]).unwrap().to_owned();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let len: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap()
            .parse()
            .unwrap();
        let body = &bytes[end + 4..end + 4 + len];
        let html = head
            .lines()
            .any(|line| line.starts_with("Content-Type: text/html"));
        replies.push(Reply {
            status,
            head,
            body: if body.is_empty() {
                Value::Null
            } else if html {
                Value::String(std::str::from_utf8(body).unwrap().into())
            } else {
                serde_json::from_slice(body).unwrap()
            },
        });
        bytes = &bytes[end + 4 + len..];
    }
    replies
}

pub(super) fn request(method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut raw = format!(
        "{method} {path} HTTP/1.1\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    raw.push_str("\r\n");
    raw.push_str(body);
    raw
}
