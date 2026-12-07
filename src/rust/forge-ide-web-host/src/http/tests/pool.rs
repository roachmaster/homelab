use super::super::pool::refuse_expired;
use std::{
    io::Read,
    net::{TcpListener, TcpStream},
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
