use super::super::{
    complete_request, read_head, refuse_expired, status_reason, write_response, LimitedBytes,
    Rejection, Request, Response, RESERVED_PREFIXES,
};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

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

#[test]
fn request_head_body_and_response_round_trip_over_loopback() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    client
        .write_all(
            b"POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nContent-Length: 5\r\nCookie: other=1; forge_ui=abc\r\n\r\nhello",
        )
        .unwrap();
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(2);
    let incoming = read_head(&mut server, deadline, &stop).unwrap();
    assert_eq!(incoming.length, 5);
    let req = complete_request(&mut server, incoming, 64, deadline, &stop).unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/forge/v1/dispatch");
    assert_eq!(req.cookie("forge_ui").unwrap(), Some("abc"));
    assert_eq!(req.body, b"hello");

    write_response(&mut server, Response::readiness_ok(), deadline).unwrap();
    drop(server);

    let mut raw = String::new();
    client.read_to_string(&mut raw).unwrap();
    assert!(raw.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(raw.contains("Content-Security-Policy:"));
    assert!(raw.ends_with(r#"{"status":"ok"}"#));
}

#[test]
fn helpers_enforce_bounds_status_reasons_and_navigation_guards() {
    assert_eq!(status_reason(200), "OK");
    assert_eq!(status_reason(413), "Content Too Large");
    assert_eq!(status_reason(599), "Service Unavailable");
    assert_eq!(Rejection::Limit.status(), 413);
    assert_eq!(Rejection::Limit.label(), "limit");

    let mut writer = LimitedBytes::new(4);
    writer.write_all(b"abcd").unwrap();
    assert!(writer.write_all(b"e").is_err());
    assert_eq!(writer.into_bytes(), b"abcd");

    let mut headers = BTreeMap::new();
    headers.insert("accept".into(), "text/html,application/xhtml+xml".into());
    headers.insert("sec-fetch-mode".into(), "navigate".into());
    headers.insert("sec-fetch-dest".into(), "document".into());
    let nav = Request {
        method: "GET".into(),
        path: "/stale-page?x=1".into(),
        headers: headers.clone(),
        body: Vec::new(),
    };
    assert!(nav.is_stale_document_navigation(RESERVED_PREFIXES));

    let api = Request {
        method: "GET".into(),
        path: "/forge/v1/dispatch".into(),
        headers,
        body: Vec::new(),
    };
    assert!(!api.is_stale_document_navigation(RESERVED_PREFIXES));
}
