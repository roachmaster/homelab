use super::super::*;
use super::fixtures::*;
use std::net::TcpListener;
use std::thread::{self, JoinHandle};
use std::time::Instant;

pub(super) struct Request {
    pub(super) line: &'static str,
    pub(super) body: Option<Value>,
    pub(super) response: Vec<u8>,
}

impl Request {
    pub(super) fn runtime(model: &str) -> Self {
        Self::get(wire(200, &json!({"state": "ready", "model": model})))
    }

    pub(super) fn get(response: Vec<u8>) -> Self {
        Self {
            line: "GET /v1/runtime HTTP/1.1",
            body: None,
            response,
        }
    }

    pub(super) fn completion(model: &str, response: Vec<u8>) -> Self {
        Self {
            line: "POST /v1/chat/completions HTTP/1.1",
            body: Some(request(model)),
            response,
        }
    }
}

pub(super) fn wire(status: u16, body: &Value) -> Vec<u8> {
    let body = body.to_string();
    format!(
        "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

pub(super) fn reply(model: &str, finish_reason: &str, content: &str) -> Value {
    json!({
        "model": model,
        "choices": [{"finish_reason": finish_reason, "message": {"role": "assistant", "content": content}}],
        "usage": {"total_tokens": 11},
    })
}

pub(super) fn chunked(body: &Value) -> Vec<u8> {
    let text = body.to_string();
    let (first, second) = text.split_at(text.len() / 2);
    format!(
        "HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\n{:x};fixture\r\n{first}\r\n{:x}\r\n{second}\r\n0\r\n\r\n",
        first.len(), second.len()
    ).into_bytes()
}

pub(super) fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + FIXTURE_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_read_timeout(Some(FIXTURE_TIMEOUT)).unwrap();
                socket.set_write_timeout(Some(FIXTURE_TIMEOUT)).unwrap();
                return socket;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "scripted HTTP request did not arrive"
                );
                thread::park_timeout(Duration::from_millis(1));
            }
            Err(error) => panic!("fixture accept failed: {error}"),
        }
    }
}

pub(super) fn listener() -> TcpListener {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

pub(super) fn check_request(
    socket: &TcpStream,
    line: &str,
    expected_body: Option<&Value>,
    port: u16,
) {
    socket.set_nonblocking(false).unwrap();
    let mut reader = BufReader::new(socket);
    let mut actual = String::new();
    reader.read_line(&mut actual).unwrap();
    assert_eq!(actual.trim_end(), line);
    let mut headers = BTreeMap::new();
    loop {
        actual.clear();
        let count = reader.read_line(&mut actual).unwrap();
        assert!(count > 0, "request ended in its headers");
        if actual == "\r\n" {
            break;
        }
        let (name, value) = actual.split_once(':').unwrap();
        assert!(headers
            .insert(name.to_ascii_lowercase(), value.trim().to_string())
            .is_none());
    }
    assert_eq!(headers["host"], format!("127.0.0.1:{port}"));
    assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(headers["connection"], "close");
    if let Some(body) = expected_body {
        let len = headers["content-length"].parse::<usize>().unwrap();
        let mut data = vec![0; len];
        reader.read_exact(&mut data).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&data).unwrap(), *body);
    } else {
        assert!(!headers.contains_key("content-length"));
    }
}

pub(super) fn http(
    script: impl IntoIterator<Item = Request>,
) -> (HttpModelAdapter, JoinHandle<()>) {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let script = script.into_iter().collect::<Vec<_>>();
    let server = thread::spawn(move || {
        for step in script {
            let mut socket = accept(&listener);
            check_request(&socket, step.line, step.body.as_ref(), port);
            socket.write_all(&step.response).unwrap();
        }
    });
    (HttpModelAdapter::new(TOKEN.into(), port), server)
}
