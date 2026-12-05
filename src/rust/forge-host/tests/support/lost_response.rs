//! Forward the caller's exact native transport bytes. Discard the first reply
//! only after the real runner has returned a settled outcome from PostgreSQL.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    thread::JoinHandle,
    time::Duration,
};

pub fn forward_control(upstream: SocketAddr, requests: usize) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!(
        "http://{}/forge/v1/dispatch",
        listener.local_addr().unwrap()
    );
    let worker = std::thread::spawn(move || {
        for index in 0..requests {
            let (mut client, _) = listener.accept().unwrap();
            let mut runner = TcpStream::connect_timeout(&upstream, Duration::from_secs(5)).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            runner
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut intake = BufReader::new(&client);
            let mut size = None;
            let mut line = String::new();
            while intake.read_line(&mut line).unwrap() > 0 {
                runner.write_all(line.as_bytes()).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some((key, value)) = line.split_once(':') {
                    if key.eq_ignore_ascii_case("Content-Length") {
                        size = Some(value.trim().parse::<usize>().unwrap());
                    }
                }
                line.clear();
            }
            let len = size.expect("native client must send bounded request body");
            assert!(len < 64 * 1024);
            let mut body = vec![0; len];
            intake.read_exact(&mut body).unwrap();
            runner.write_all(&body).unwrap();
            let mut reply = Vec::new();
            runner.take(128 * 1024).read_to_end(&mut reply).unwrap();
            if index == 0 {
                assert!(reply.starts_with(b"HTTP/1.1 200 ") || reply.starts_with(b"HTTP/1.1 202 "));
            } else {
                client.write_all(&reply).unwrap();
            }
        }
    });
    (endpoint, worker)
}
