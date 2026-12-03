use super::*;
fn parse(raw: &[u8]) -> Result<Request, ProxyError> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut reader, _) = listener.accept().unwrap();
    writer.write_all(raw).unwrap();
    writer.shutdown(std::net::Shutdown::Write).unwrap();
    request(&mut reader)
}
#[test]
fn request_framing_is_closed_and_bounded() {
    for raw in [
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1048577\r\n\r\n",
 "POST /v1/operation HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nContent-Length: 20\r\n\r\n{}",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer first\r\nAuthorization: Bearer second\r\n\r\n"
] {assert!(parse(raw.as_bytes()).is_err());}
    assert_eq!(
        parse(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap()
            .path,
        "/health"
    );
}
