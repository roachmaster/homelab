use super::super::*;
use super::fixtures::*;
use super::http_fixture::*;
use std::sync::mpsc;
use std::thread;

#[test]
fn http_model_load_and_chunked_completion_are_bound_to_the_selected_model() {
    let (adapter, server) = http([
        Request::get(wire(
            200,
            &json!({"state": "loading", "model": FIRST_MODEL}),
        )),
        Request {
            line: "PUT /v1/runtime HTTP/1.1",
            body: Some(json!({"model": NEXT_MODEL})),
            response: wire(200, &json!({"state": "ready", "model": NEXT_MODEL})),
        },
        Request::runtime(NEXT_MODEL),
        Request::completion(
            NEXT_MODEL,
            chunked(&reply(NEXT_MODEL, "stop", "completed from chunks")),
        ),
    ]);

    assert_eq!(adapter.ready_model(), Ok(None));
    adapter.load_model(NEXT_MODEL).unwrap();
    assert_eq!(
        adapter.generate(NEXT_MODEL, &request(NEXT_MODEL), false, &StopFlag::new()),
        Ok((
            "completed from chunks".to_string(),
            json!({"total_tokens": 11}),
            "stop".into()
        ))
    );
    server.join().unwrap();
}

#[test]
fn http_refuses_wrong_runtime_before_submitting_generation() {
    let (adapter, server) = http([
        Request {
            line: "PUT /v1/runtime HTTP/1.1",
            body: Some(json!({"model": NEXT_MODEL})),
            response: wire(200, &json!({"state": "ready", "model": FIRST_MODEL})),
        },
        Request::runtime(FIRST_MODEL),
    ]);
    assert_eq!(
        adapter.load_model(NEXT_MODEL),
        Err(ModelError::new(502, "invalid_forge_runtime"))
    );
    assert_eq!(
        adapter.generate(NEXT_MODEL, &request(NEXT_MODEL), false, &StopFlag::new()),
        Err(ModelError::new(409, "model_not_ready"))
    );
    server.join().unwrap();
}

#[test]
fn http_requires_usable_content_and_explicit_permission_for_partial_output() {
    let mut partial = reply(FIRST_MODEL, "length", "bounded answer");
    partial["usage"] = json!([123]);
    let (adapter, server) = http([
        Request::runtime(FIRST_MODEL),
        Request::completion(FIRST_MODEL, wire(200, &partial)),
        Request::runtime(FIRST_MODEL),
        Request::completion(FIRST_MODEL, wire(200, &partial)),
        Request::runtime(FIRST_MODEL),
        Request::completion(FIRST_MODEL, wire(200, &reply(FIRST_MODEL, "length", "   "))),
    ]);
    let stop = StopFlag::new();
    let request = request(FIRST_MODEL);

    assert_eq!(
        adapter.generate(FIRST_MODEL, &request, false, &stop),
        Err(ModelError::new(422, "output_budget_exhausted"))
    );
    assert_eq!(
        adapter.generate(FIRST_MODEL, &request, true, &stop),
        Ok(("bounded answer".into(), json!({}), "length".into()))
    );
    assert_eq!(
        adapter.generate(FIRST_MODEL, &request, true, &stop),
        Err(ModelError::new(422, "output_budget_exhausted"))
    );
    server.join().unwrap();
}

#[test]
fn http_rejects_untrusted_completion_documents() {
    let mut wrong_role = reply(FIRST_MODEL, "stop", "wrong sender");
    wrong_role["choices"][0]["message"]["role"] = json!("user");
    let mut missing_message = reply(FIRST_MODEL, "stop", "missing");
    missing_message["choices"][0]
        .as_object_mut()
        .unwrap()
        .remove("message");
    for body in [
        json!({"choices": []}),
        missing_message,
        wrong_role,
        reply(NEXT_MODEL, "stop", "wrong model"),
        reply(FIRST_MODEL, "filtered", "wrong termination"),
        reply(FIRST_MODEL, "stop", "unexpected\0control"),
        reply(FIRST_MODEL, "stop", &"a".repeat(65_537)),
    ] {
        let (adapter, server) = http([
            Request::runtime(FIRST_MODEL),
            Request::completion(FIRST_MODEL, wire(200, &body)),
        ]);
        assert_eq!(
            adapter.generate(FIRST_MODEL, &request(FIRST_MODEL), true, &StopFlag::new()),
            Err(ModelError::new(502, "invalid_forge_reply"))
        );
        server.join().unwrap();
    }
}

#[test]
fn http_maps_busy_timeout_mail_and_unavailable_statuses() {
    let mut mail = request(MAIL_MODEL);
    mail["mail_profile"] = json!({"key": "fixture"});
    let (adapter, server) = http([
        Request::get(wire(409, &json!({}))),
        Request::get(wire(504, &json!({}))),
        Request::get(wire(418, &json!({}))),
        Request::runtime(MAIL_MODEL),
        Request {
            line: "POST /v1/chat/completions HTTP/1.1",
            body: Some(mail.clone()),
            response: wire(422, &json!({})),
        },
    ]);
    for code in ["forge_busy", "forge_timeout", "forge_unavailable"] {
        assert_eq!(adapter.ready_model(), Err(ModelError::new(502, code)));
    }
    assert_eq!(
        adapter.generate(MAIL_MODEL, &mail, false, &StopFlag::new()),
        Err(ModelError::new(422, "mail_profile_mismatch"))
    );
    server.join().unwrap();
}

#[test]
fn http_rejects_malformed_response_framing_and_bounded_sizes() {
    let fixtures = [
        (b"not an HTTP status\r\n\r\n".to_vec(), "forge_unavailable"),
        (
            b"HTTP/1.1 200 Mock\r\n\r\nnot JSON".to_vec(),
            "invalid_forge_reply",
        ),
        (
            format!(
                "HTTP/1.1 200 Mock\r\nContent-Length: {}\r\n\r\n",
                MAX_BODY + 1
            )
            .into_bytes(),
            "forge_response_too_large",
        ),
        (
            format!(
                "HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                MAX_BODY + 1
            )
            .into_bytes(),
            "forge_response_too_large",
        ),
        (
            b"HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\nx\r\n".to_vec(),
            "forge_unavailable",
        ),
        (
            b"HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n}no".to_vec(),
            "invalid_forge_reply",
        ),
    ];
    for (response, code) in fixtures {
        let (adapter, server) = http([Request::get(response)]);
        assert_eq!(adapter.ready_model(), Err(ModelError::new(502, code)));
        server.join().unwrap();
    }
}

#[test]
fn http_does_not_write_a_request_if_the_attempt_is_already_stopped() {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        let _ = socket.set_nonblocking(false);
        let mut byte = [0];
        assert_eq!(socket.read(&mut byte).unwrap(), 0);
    });
    let stop = StopFlag::new();
    stop.set();

    assert_eq!(
        HttpModelAdapter::new(TOKEN.into(), port).generate(
            FIRST_MODEL,
            &request(FIRST_MODEL),
            false,
            &stop
        ),
        Err(ModelError::new(409, "lease_lost"))
    );
    server.join().unwrap();
}

#[test]
fn http_interrupt_shuts_down_the_current_inference_exchange() {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let (observed, pending) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut runtime = accept(&listener);
        check_request(&runtime, "GET /v1/runtime HTTP/1.1", None, port);
        runtime
            .write_all(&wire(200, &json!({"state": "ready", "model": FIRST_MODEL})))
            .unwrap();
        drop(runtime);

        let mut generation = accept(&listener);
        check_request(
            &generation,
            "POST /v1/chat/completions HTTP/1.1",
            Some(&request(FIRST_MODEL)),
            port,
        );
        observed.send(()).unwrap();
        let mut byte = [0];
        assert_eq!(generation.read(&mut byte).unwrap(), 0);
    });
    let adapter = Arc::new(HttpModelAdapter::new(TOKEN.into(), port));
    let inference = adapter.clone();
    let handle = thread::spawn(move || {
        inference.generate(FIRST_MODEL, &request(FIRST_MODEL), false, &StopFlag::new())
    });

    pending
        .recv_timeout(FIXTURE_TIMEOUT)
        .expect("completion request was not observed");
    adapter.interrupt();

    assert_eq!(
        handle.join().unwrap(),
        Err(ModelError::new(502, "forge_unavailable"))
    );
    server.join().unwrap();
}

fn expect_client_closed(socket: &mut TcpStream) {
    let mut byte = [0];
    match socket.read(&mut byte) {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        outcome => panic!("completed exchange still holds its client socket: {outcome:?}"),
    }
}

#[test]
fn http_completed_exchange_releases_its_socket_while_the_adapter_is_live() {
    for (response, expected) in [
        (
            chunked(&json!({"state": "ready", "model": FIRST_MODEL})),
            Ok(Some(FIRST_MODEL.to_string())),
        ),
        (
            b"HTTP/1.1 409 Mock\r\nContent-Length: 0\r\n\r\n".to_vec(),
            Err(ModelError::new(502, "forge_busy")),
        ),
    ] {
        let listener = listener();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            check_request(&socket, "GET /v1/runtime HTTP/1.1", None, port);
            socket.write_all(&response).unwrap();
            expect_client_closed(&mut socket);
        });
        let adapter = HttpModelAdapter::new(TOKEN.into(), port);

        assert_eq!(adapter.ready_model(), expected);
        server.join().unwrap();
        // Keep the adapter alive through the close check.
        drop(adapter);
    }
}

#[test]
fn http_older_completion_keeps_the_newer_exchange_interruptible() {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let (received, waiting) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut older = accept(&listener);
        check_request(&older, "GET /v1/runtime HTTP/1.1", None, port);
        received.send(()).unwrap();

        let mut newer = accept(&listener);
        check_request(&newer, "GET /v1/runtime HTTP/1.1", None, port);
        older
            .write_all(&chunked(&json!({"state": "ready", "model": FIRST_MODEL})))
            .unwrap();
        expect_client_closed(&mut older);
        expect_client_closed(&mut newer);
    });
    let adapter = Arc::new(HttpModelAdapter::new(TOKEN.into(), port));
    let older_adapter = adapter.clone();
    let older = thread::spawn(move || older_adapter.ready_model());
    waiting
        .recv_timeout(FIXTURE_TIMEOUT)
        .expect("older request was not observed");
    let newer_adapter = adapter.clone();
    let newer = thread::spawn(move || newer_adapter.ready_model());

    assert_eq!(older.join().unwrap(), Ok(Some(FIRST_MODEL.to_string())));
    adapter.interrupt();

    assert_eq!(
        newer.join().unwrap(),
        Err(ModelError::new(502, "forge_unavailable"))
    );
    server.join().unwrap();
}
