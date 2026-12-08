#[test]
fn legacy_or_unknown_asset_abi_is_rejected_before_host_admission() {
    for (abi, expected_error) in (0..=18)
        .chain([20, 65_535])
        .map(|abi| (json!(abi), "asset versions/count"))
        .chain(
            [
                json!(null),
                json!(true),
                json!("16"),
                json!(-1),
                json!(16.0),
                json!(65_536),
                json!([]),
                json!({}),
            ]
            .into_iter()
            .map(|abi| (abi, "asset manifest")),
        )
    {
        let f = Files::new();
        let path = f.0.join("manifest.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest["abi_version"] = abi;
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let group = register_host("ui", config(&f)).unwrap();
        let ((), factory) = Registry::new()
            .register(group)
            .unwrap()
            .freeze()
            .unwrap()
            .into_factories();
        let calls = Rc::new(Cell::new(0));
        let ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::from([(
            "lab".into(),
            Box::new(Fake(Rc::clone(&calls))) as Box<dyn InspectionPort>,
        )]);
        assert!(matches!(
            factory.create_with_ports(ports),
            Err(forge_portal_web::HostError::Configuration(message)) if message == expected_error
        ));
        assert_eq!(calls.get(), 0);
    }
}

#[test]
fn held_body_expires_without_pairing_or_remote_effects() {
    let f = Files::new();
    let mut c = config(&f);
    c.limits.request_timeout = Duration::from_millis(100);
    let group = register_host("ui", c).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let calls = Rc::new(Cell::new(0));
    let ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::from([(
        "lab".into(),
        Box::new(Fake(Rc::clone(&calls))) as Box<dyn InspectionPort>,
    )]);
    let h = factory.create_with_ports(ports).unwrap();
    let request = post(
        &h,
        "ui.session.open",
        json!({"kind":"pair","request_id":"request-1","code":h.pairing_code().unwrap()}),
        "",
    );
    let address = h.local_addr().unwrap();
    let client = thread::spawn(move || {
        let mut s = TcpStream::connect(address).unwrap();
        let split = request.len() - 1;
        s.write_all(&request.as_bytes()[..split]).unwrap();
        thread::sleep(Duration::from_millis(180));
        let _ = s.write_all(&request.as_bytes()[split..]);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    });
    let start = std::time::Instant::now();
    loop {
        if h.serve_next(&AtomicBool::new(false)).unwrap() == ServeOutcome::Served {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(!client.join().unwrap().contains("200 OK"));
    assert!(h.pairing_code().is_some());
    assert_eq!(calls.get(), 0);
}
#[test]
fn stop_during_held_body_prevents_admission() {
    use std::sync::{atomic::Ordering, Arc};
    let f = Files::new();
    let (h, calls) = host(&f);
    let request = post(
        &h,
        "ui.session.open",
        json!({"kind":"pair","request_id":"request-1","code":h.pairing_code().unwrap()}),
        "",
    );
    let address = h.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    let client = thread::spawn(move || {
        let mut s = TcpStream::connect(address).unwrap();
        let split = request.len() - 1;
        s.write_all(&request.as_bytes()[..split]).unwrap();
        thread::sleep(Duration::from_millis(20));
        signal.store(true, Ordering::Release);
        let _ = s.write_all(&request.as_bytes()[split..]);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    });
    loop {
        match h.serve_next(&stop).unwrap() {
            ServeOutcome::Served | ServeOutcome::Stopped => break,
            ServeOutcome::Idle => thread::sleep(Duration::from_millis(1)),
        }
    }
    assert!(!client.join().unwrap().contains("200 OK"));
    assert!(h.pairing_code().is_some());
    assert_eq!(calls.get(), 0);
}
#[test]
fn session_expiry_and_duplicate_cookie_fail_closed() {
    let f = Files::new();
    let mut c = config(&f);
    c.limits.session_ttl = Duration::from_millis(40);
    let group = register_host("ui", c).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let calls = Rc::new(Cell::new(0));
    let ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::from([(
        "lab".into(),
        Box::new(Fake(Rc::clone(&calls))) as Box<dyn InspectionPort>,
    )]);
    let h = factory.create_with_ports(ports).unwrap();
    let (cookie, csrf, epoch) = paired(&h);
    let request = inspect(
        &h,
        &format!("{cookie}; {cookie}"),
        &csrf,
        &epoch,
        "workspace",
    );
    assert!(exchange(&h, request).starts_with("HTTP/1.1 400"));
    thread::sleep(Duration::from_millis(50));
    assert!(
        exchange(&h, inspect(&h, &cookie, &csrf, &epoch, "workspace")).starts_with("HTTP/1.1 401")
    );
    assert_eq!(calls.get(), 0);
}
#[cfg(unix)]
#[test]
fn symlink_assets_are_rejected_even_with_matching_hash() {
    let f = Files::new();
    fs::rename(f.0.join("main.js"), f.0.join("hidden.js")).unwrap();
    std::os::unix::fs::symlink("hidden.js", f.0.join("main.js")).unwrap();
    let group = register_host("ui", config(&f)).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::from([(
        "lab".into(),
        Box::new(Fake(Rc::new(Cell::new(0)))) as Box<dyn InspectionPort>,
    )]);
    assert!(factory.create_with_ports(ports).is_err());
}
struct Slow {
    calls: Rc<Cell<usize>>,
    expiry: Rc<Cell<u64>>,
}
impl InspectionPort for Slow {
    fn inspect(&self, r: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
        self.expiry.set(r.expires_unix_ms);
        thread::sleep(Duration::from_millis(130));
        Fake(Rc::clone(&self.calls)).inspect(r)
    }
}
#[test]
fn slow_trusted_port_cannot_return_late_http_success() {
    let f = Files::new();
    let mut c = config(&f);
    c.limits.request_timeout = Duration::from_millis(100);
    let group = register_host("ui", c).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let calls = Rc::new(Cell::new(0));
    let expiry = Rc::new(Cell::new(0));
    let ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::from([(
        "lab".into(),
        Box::new(Slow {
            calls: Rc::clone(&calls),
            expiry: Rc::clone(&expiry),
        }) as Box<dyn InspectionPort>,
    )]);
    let h = factory.create_with_ports(ports).unwrap();
    let (cookie, csrf, epoch) = paired(&h);
    let before = forge_remote::now_unix_ms().unwrap();
    let request = inspect(&h, &cookie, &csrf, &epoch, "workspace")
        .replace(&(before + 4000).to_string(), &(before + 90).to_string());
    // Build a canonical expiry independently of helper's wall-clock sampling.
    let future = before + 90;
    let mut request = request;
    let body_start = request.find("\r\n\r\n").unwrap() + 4;
    let mut body: Value = serde_json::from_str(&request[body_start..]).unwrap();
    body["request"]["expires_unix_ms"] = json!(future);
    request=post(&h,"ide.inspect",body,&format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\nForge-Target-Node: node\r\nForge-Target-Incarnation: host\r\nForge-Expires-Unix-Ms: {future}\r\n"));
    let response = exchange(&h, request);
    assert!(!response.contains("200 OK"));
    assert_eq!(calls.get(), 1);
    assert!(expiry.get() <= future);
}

#[test]
fn actual_host_factory_roundtrips_mtls_and_agent_policy_denies_alias() {
    let (refused, reply, permitted) = browser_peer_exchange();
    assert!(refused.starts_with("HTTP/1.1 401"));
    assert!(reply.contains(r#""kind":"report""#));
    assert_eq!(permitted, 1);
}

fn browser_peer_exchange() -> (String, String, usize) {
    use forge_core::provider::Factory;
    use forge_ide::remote::{InspectCommand, ReportLimits};
    use forge_remote_https::{
        gateway::{
            register_gateway_server, GatewayLimits, GatewayServerConfig,
            ServeOutcome as GatewayOutcome,
        },
        ide::IdeCodec,
        CertificateIdentity,
    };
    use rcgen::{
        BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
        KeyUsagePurpose,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    };
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let key = KeyPair::generate().unwrap();
    let root = ca.self_signed(&key).unwrap().der().to_vec();
    let issuer = Issuer::new(ca, key);
    let leaf = |name: &str, usage| {
        let mut p = CertificateParams::new(vec![name.into()]).unwrap();
        p.extended_key_usages = vec![usage];
        let k = KeyPair::generate().unwrap();
        let cert = p.signed_by(&k, &issuer).unwrap();
        Credentials {
            certificate_chain: vec![cert.der().to_vec()],
            private_key_pkcs8: k.serialize_der(),
        }
    };
    let server_credentials = leaf("localhost", ExtendedKeyUsagePurpose::ServerAuth);
    let client_credentials = leaf("reader", ExtendedKeyUsagePurpose::ClientAuth);
    let server_config = GatewayServerConfig {
        address: "127.0.0.1:0".parse().unwrap(),
        allow_non_loopback: false,
        client_roots: vec![root.clone()],
        credentials: server_credentials,
        identities: vec![CertificateIdentity {
            certificate_der: client_credentials.certificate_chain[0].clone(),
            subject: "operator".into(),
        }],
        limits: GatewayLimits {
            accept_poll: Duration::from_millis(20),
            ..GatewayLimits::default()
        },
    };
    let (tx, rx) = mpsc::channel();
    let effects = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&effects);
    let server = thread::spawn(move || {
        let ((), factory) = Registry::new()
            .register(register_gateway_server("gateway", server_config).unwrap())
            .unwrap()
            .freeze()
            .unwrap()
            .into_factories();
        let server = factory.create().unwrap();
        tx.send(server.local_addr().unwrap()).unwrap();
        let codec = IdeCodec::new(ReportLimits::default()).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(8);
        let mut handled = 0;
        while handled < 2 && std::time::Instant::now() < until {
            let result = server
                .serve_next(&codec, |call, context| {
                    assert_eq!(context.subject(), "operator");
                    let InspectCommand::Project(alias) = call.request.payload;
                    if alias.as_str() != "workspace" {
                        return Err(RemoteError::Forbidden);
                    }
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(InspectReply {
                        responder: call.target,
                        response: Response {
                            header: (&call.request.header).into(),
                            payload: ProjectReport {
                                format_version: 1,
                                complete: true,
                                entries: 1,
                                files: 0,
                                bytes_read: 0,
                                tree: TreeNode {
                                    name: Name::Utf8(".".into()),
                                    detail: Entry::Directory { children: vec![] },
                                },
                            },
                        },
                    })
                })
                .unwrap();
            if result == GatewayOutcome::Handled {
                handled += 1;
            }
        }
        assert_eq!(handled, 2);
    });
    let address = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let f = Files::new();
    let mut c = config(&f);
    c.nodes[0].projects.push("denied".into());
    c.nodes[0].transport = ClientConfig::MutualTls {
        address,
        server_name: "localhost".into(),
        target: Target::new("node", "host").unwrap(),
        roots: vec![root],
        credentials: client_credentials,
        limits: Limits::default(),
    };
    let ((), factory) = Registry::new()
        .register(register_host("ui", c).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let h = factory.create().unwrap();
    let (cookie, csrf, epoch) = paired(&h);
    let forged =
        "X-Forwarded-Client-Cert: forged-client\r\nCf-Access-Jwt-Assertion: forged-token\r\n";
    let with_headers = |r: String| r.replacen("Host: ", &format!("{forged}Host: "), 1);
    let refused = exchange(
        &h,
        with_headers(inspect(&h, "forge_ui=foreign", &csrf, &epoch, "workspace")),
    );
    assert!(refused.starts_with("HTTP/1.1 401"));
    let ok = exchange(
        &h,
        with_headers(inspect(&h, &cookie, &csrf, &epoch, "workspace")),
    );
    assert!(ok.contains("\"kind\":\"report\""), "{ok}");
    let denied = exchange(&h, inspect(&h, &cookie, &csrf, &epoch, "denied"));
    assert!(denied.contains("\"category\":\"denied\""), "{denied}");
    assert_eq!(effects.load(Ordering::SeqCst), 1);
    server.join().unwrap();
    (refused, ok, effects.load(Ordering::SeqCst))
}

#[test]
fn binary_help_does_not_load_config_or_bind() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_forge-ide-web-host"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("serve --config"));
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_forge-ide-web-host"))
        .arg("unknown")
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[cfg(unix)]
#[test]
fn retired_chat_and_mail_destinations_are_rejected_before_upstream_io() {
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    upstream.set_nonblocking(true).unwrap();
    let token_path = files.0.join("runner.token");
    fs::write(&token_path, "0123456789abcdef".repeat(4)).unwrap();
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut settings = config(&files);
    settings.chat = Some(forge_portal_web::ChatConfig {
        endpoint: upstream.local_addr().unwrap(),
        token_file: token_path,
        workspace_persistence: true,
        async_dispatch: true,
        mail_enabled: true,
        mail_archive_enabled: true,
    });
    let (host, calls) = host_with_config(settings);
    let (cookie, csrf, _) = paired(&host);
    let auth = format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\n");
    let uuid = "4fb285b2-5a53-4caa-90b6-d0aff012c0a4";
    for (destination, body) in [
        (
            "ide.chat",
            json!({"kind":"chat","request":{"request_id":"request-1","messages":[{"role":"user","content":"hi"}]}}),
        ),
        (
            "ide.propose_edit",
            json!({"kind":"propose_edit","request":{"request_id":"request-1","messages":[{"role":"user","content":"hi"}]}}),
        ),
        (
            "ide.chat.history.list",
            json!({"kind":"chat_history_list","request_id":"request-1","limit":10,"cursor":null}),
        ),
        (
            "ide.chat.history.delete",
            json!({"kind":"chat_history_delete","request_id":"request-1","chat_id":uuid,"expected_revision":1}),
        ),
        (
            "ide.chat.run.submit",
            json!({"kind":"chat_run_submit","request_id":"request-1","chat_id":uuid,"content":"hi","idempotency_key":uuid}),
        ),
        (
            "ide.chat.run.models",
            json!({"kind":"chat_run_models","request_id":"request-1"}),
        ),
        (
            "ide.mail.list",
            json!({"kind":"mail_list","request_id":"request-1"}),
        ),
        (
            "ide.mail.send",
            json!({"kind":"mail_send","request_id":"request-1","thread_id":uuid,"subject":"Hi","content":"Hello","idempotency_key":uuid}),
        ),
        (
            "ide.mail.archive",
            json!({"kind":"mail_archive_thread","request_id":"request-1","thread_id":uuid,"expected_revision":1}),
        ),
    ] {
        let response = exchange(&host, post(&host, destination, body, &auth));
        assert!(
            response.starts_with("HTTP/1.1 400") || response.starts_with("HTTP/1.1 401"),
            "{destination} must be rejected: {response}"
        );
        assert_eq!(
            upstream.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "{destination} must not contact upstream"
        );
    }
    for body in [
        json!({"operation":"restore","tab":"a".repeat(32)}),
        json!({"operation":"restore","tab":"a".repeat(32),"preserve_chat":false}),
        json!({"operation":"restore","tab":"a".repeat(32),"history":true,"models":true}),
        json!({"operation":"restore","tab":"a".repeat(32),"preserve_chat":true,"history":true}),
        json!({"operation":"save","tab":"a".repeat(32),"lease":"b".repeat(64),"revision":1,"snapshot":workspace_snapshot("retained"),"preserve_chat":false}),
    ] {
        let response = exchange(&host, workspace_post(&host, &body, Some((&cookie, &csrf))));
        assert!(
            response.starts_with("HTTP/1.1 400"),
            "retired workspace controls must reject before relay: {response}"
        );
        assert_eq!(
            upstream.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    assert_eq!(calls.get(), 0);
}

#[test]
fn legacy_mail_and_agents_entry_paths_redirect_to_agents_fragment() {
    let files = Files::new();
    let (host, _) = host(&files);
    let address = host.local_addr().unwrap();
    for path in ["/mail", "/mail/", "/agents", "/agents/"] {
        for method in ["GET", "HEAD"] {
            let response = exchange(
                &host,
                format!("{method} {path} HTTP/1.1\r\nHost: {address}\r\n\r\n"),
            );
            assert!(
                response.starts_with("HTTP/1.1 302 Found"),
                "{method} {path}: {response}"
            );
            assert!(
                response.contains("Location: /#agents\r\n"),
                "{method} {path}: {response}"
            );
        }
        let post_resp = exchange(
            &host,
            format!("POST {path} HTTP/1.1\r\nHost: {address}\r\n\r\n"),
        );
        assert!(
            post_resp.starts_with("HTTP/1.1 405 Method Not Allowed"),
            "POST {path}: {post_resp}"
        );
    }
}

#[test]
fn workspace_endpoint_round_trips_legacy_chat_and_strips_top_level_mail() {
    let files = Files::new();
    let (host, _) = host(&files);
    let (cookie, csrf, _) = paired(&host);
    let address = host.local_addr().unwrap();
    let origin = host.origin().to_owned();
    let ws_post = |body: Value| {
        let raw = body.to_string();
        exchange(
            &host,
            format!(
                "POST /forge/v1/dispatch/workspace HTTP/1.1\r\nHost: {address}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nCookie: {cookie}\r\nForge-CSRF: {csrf}\r\nContent-Length: {}\r\n\r\n{raw}",
                raw.len()
            ),
        )
    };
    let tab = "a".repeat(32);
    let restored = ws_post(json!({"operation":"restore","tab":tab,"preserve_chat":true}));
    assert!(restored.starts_with("HTTP/1.1 200 OK"), "{restored}");
    let body: Value = serde_json::from_str(restored.split_once("\r\n\r\n").unwrap().1).unwrap();
    let lease = body["lease"].as_str().unwrap().to_owned();
    assert!(body["snapshot"].is_null());

    let legacy_snapshot = json!({
        "chat": {
            "selected": 0,
            "conversations": [{
                "messages": [
                    {"role":"user","content":"Retained question"},
                    {"role":"assistant","content":"Retained answer"}
                ],
                "draft": "Keep me"
            }]
        },
        "mail": {"active": true, "draft": "legacy mail payload"},
        "workbench": null,
        "workbench_open": true
    });
    let saved = ws_post(json!({
        "operation": "save",
        "tab": tab,
        "lease": lease,
        "revision": 1,
        "snapshot": legacy_snapshot,
        "preserve_chat": true
    }));
    assert!(saved.starts_with("HTTP/1.1 200 OK"), "{saved}");

    let restored_again = ws_post(json!({"operation":"restore","tab":tab,"preserve_chat":true}));
    assert!(
        restored_again.starts_with("HTTP/1.1 200 OK"),
        "{restored_again}"
    );
    let restored_body: Value =
        serde_json::from_str(restored_again.split_once("\r\n\r\n").unwrap().1).unwrap();
    let snapshot = &restored_body["snapshot"];
    assert_eq!(snapshot["chat"]["conversations"][0]["draft"], "Keep me");
    assert_eq!(snapshot["workbench_open"], true);
    assert!(snapshot.get("mail").is_none());
}
