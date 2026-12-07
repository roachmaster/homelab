//! Exercises the proxy store over a bounded, loopback-only HTTP fixture.
use super::super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

fn with_reply<T>(
    route: &str,
    expected: Value,
    status: u16,
    response: &str,
    exercise: impl FnOnce(&mut GpuProxyStore) -> T,
) -> T {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let mut store = GpuProxyStore::new(&endpoint, "fixture-token").unwrap();
    std::thread::scope(|scope| {
        let server = scope.spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err)
                        if err.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(err) => panic!("proxy fixture did not receive a request: {err}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            let timeout = Some(Duration::from_secs(2));
            stream.set_read_timeout(timeout).unwrap();
            stream.set_write_timeout(timeout).unwrap();
            let mut request = BufReader::new(&mut stream);
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            assert_eq!(line, format!("POST {route} HTTP/1.1\r\n"));
            let mut headers = std::collections::BTreeMap::new();
            loop {
                line.clear();
                assert_ne!(request.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.trim_end().split_once(':').unwrap();
                assert!(headers
                    .insert(name.to_ascii_lowercase(), value.trim().to_owned())
                    .is_none());
            }
            assert_eq!(headers["authorization"], "Bearer fixture-token");
            assert_eq!(headers["content-type"], "application/json");
            let length = headers["content-length"].parse::<usize>().unwrap();
            assert!(length <= 4096);
            let mut body = vec![0; length];
            request.read_exact(&mut body).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
            write!(
                stream,
                "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            )
            .unwrap();
        });
        let result = exercise(&mut store);
        server.join().unwrap();
        result
    })
}

fn with_operation<T>(
    name: &str,
    args: Value,
    result: Value,
    exercise: impl FnOnce(&mut GpuProxyStore) -> T,
) -> T {
    with_reply(
        "/v1/operation",
        json!({"operation":format!("fn.forge_agent_worker_api.{name}"),"args":args}),
        200,
        &json!({"status":"ok","result":result}).to_string(),
        exercise,
    )
}

#[test]
fn proxy_transmits_gpu_lifecycle_arguments_and_decodes_the_lease() {
    with_operation(
        "advertise",
        json!({"p_model":"fixture","p_ready":true}),
        json!({}),
        |store| store.advertise("fixture", true).unwrap(),
    );
    let selected = with_operation(
        "next_model",
        json!({"p_models":["fixture"]}),
        json!({"value":"fixture"}),
        |store| store.next_model(&["fixture".into()]).unwrap(),
    );
    assert_eq!(selected.as_deref(), Some("fixture"));
    let job = with_operation(
        "claim",
        json!({"p_model":"fixture"}),
        json!({"run_id":"run","model":"fixture","attempt_token":"attempt",
            "messages":[],"max_tokens":16,"temperature":0,"allow_partial":true}),
        |store| store.claim("fixture").unwrap().unwrap(),
    );
    assert_eq!(job.run_id, "run");
    assert_eq!(job.attempt_token, "attempt");
    assert_eq!(job.model, "fixture");
    assert_eq!(job.max_tokens, 16);
    assert!(job.allow_partial);
    let renewed = with_operation(
        "renew",
        json!({"p_run":"run","p_token":"attempt"}),
        json!({"value":false}),
        |store| store.renew(&job.run_id, &job.attempt_token).unwrap(),
    );
    assert!(!renewed);
    with_operation(
        "publish",
        json!({"p_run":"run","p_token":"attempt","p_result":{"outcome":"passed"}}),
        json!({}),
        |store| {
            store
                .publish(
                    &job.run_id,
                    &job.attempt_token,
                    &json!({"outcome":"passed"}),
                )
                .unwrap()
        },
    );
}

#[test]
fn proxy_keeps_empty_work_and_invalid_leases_distinct() {
    assert_eq!(
        with_operation("claim", json!({"p_model":"idle"}), json!({}), |store| store
            .claim("idle")),
        Ok(None)
    );
    assert_eq!(
        with_operation("next_model", json!({"p_models":[]}), json!({}), |store| {
            store.next_model(&[])
        }),
        Ok(None)
    );
    assert_eq!(
        with_operation(
            "renew",
            json!({"p_run":"run","p_token":"attempt"}),
            json!({"value":"yes"}),
            |store| store.renew("run", "attempt")
        ),
        Err(WorkerError::protocol("Invalid renewal result"))
    );
    assert_eq!(
        with_operation(
            "claim",
            json!({"p_model":"fixture"}),
            json!({"run_id":123}),
            |store| store.claim("fixture")
        ),
        Err(WorkerError::protocol("gpu job run_id is not text"))
    );
}

#[test]
fn proxy_rejects_non_success_and_ambiguous_json_and_requests_notifications() {
    let expected = json!({"operation":"fn.forge_agent_worker_api.advertise",
        "args":{"p_model":"fixture","p_ready":false}});
    for (status, payload, expected_error) in [
        (
            403,
            "{}",
            WorkerError::store(403, "proxy_rejected", "GPU proxy rejected request"),
        ),
        (
            200,
            r#"{"status":"ok","result":{},"result":{}}"#,
            WorkerError::protocol("Invalid GPU proxy response"),
        ),
        (
            200,
            r#"{"status":"ok","result":[]}"#,
            WorkerError::protocol("Missing GPU operation result"),
        ),
    ] {
        let result = with_reply(
            "/v1/operation",
            expected.clone(),
            status,
            payload,
            |store| store.advertise("fixture", false),
        );
        assert_eq!(result, Err(expected_error));
    }
    with_reply(
        "/v1/notifications",
        json!({"channel":"forge_agent_jobs","timeout_seconds":0}),
        503,
        "{}",
        |store| store.wait(0.0),
    );
}
