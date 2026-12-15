#[test]
fn source_uses_only_current_report_entry_and_revalidates_substituted_port() {
    let files = Files::new();
    let group = register_host("source-host", config(&files)).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let reads = Rc::new(Cell::new(0));
    let corrupt = Rc::new(Cell::new(false));
    let ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::from([(
        "lab".into(),
        Box::new(SourcePort {
            reads: Rc::clone(&reads),
            corrupt: Rc::clone(&corrupt),
        }) as Box<dyn InspectionPort>,
    )]);
    let host = factory.create_with_ports(ports).unwrap();
    let (cookie, csrf, epoch) = paired(&host);
    let expires = forge_remote::now_unix_ms().unwrap() + 4000;
    let headers=format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\nForge-Target-Node: node\r\nForge-Target-Incarnation: host\r\nForge-Expires-Unix-Ms: {expires}\r\n");
    let body = json!({"kind":"source","request":{"token":{"session_epoch":epoch,"revision":2,"request_id":"request-1"},"report":{"session_epoch":epoch,"revision":1,"request_id":"request-1"},"node_key":"lab","target_node":"node","target_incarnation":"host","project":"workspace","destination":"ide.source","contract_version":1,"expires_unix_ms":expires,"entry":1}});
    // No accepted report is not source authority.
    assert!(
        exchange(&host, post(&host, "ide.source", body.clone(), &headers))
            .starts_with("HTTP/1.1 401")
    );
    assert!(
        exchange(&host, inspect(&host, &cookie, &csrf, &epoch, "workspace"))
            .starts_with("HTTP/1.1 200")
    );
    for mutation in 0..8 {
        let mut bad = body.clone();
        match mutation {
            0 => bad["request"]["report"]["revision"] = 99.into(),
            1 => bad["request"]["report"]["session_epoch"] = "old".into(),
            2 => bad["request"]["token"]["session_epoch"] = "old".into(),
            3 => bad["request"]["entry"] = 0.into(),
            4 => bad["request"]["entry"] = 999.into(),
            5 => bad["request"]["project"] = "other".into(),
            6 => bad["request"]["node_key"] = "other".into(),
            _ => bad["request"]["path"] = "/secret".into(),
        }
        let response = exchange(&host, post(&host, "ide.source", bad, &headers));
        assert!(
            response.starts_with("HTTP/1.1 401") || response.starts_with("HTTP/1.1 400"),
            "mutation {mutation}: {response}"
        );
    }
    let denied = exchange(
        &host,
        post(
            &host,
            "ide.source",
            body.clone(),
            &headers.replace(&csrf, "wrong-csrf"),
        ),
    );
    assert!(denied.starts_with("HTTP/1.1 401"));
    assert_eq!(reads.get(), 0);
    let response = exchange(&host, post(&host, "ide.source", body.clone(), &headers));
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let value: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        value["event"]["result"]["outcome"]["document"]["text"],
        "exact café <script> text\n"
    );
    assert_eq!(reads.get(), 1);
    corrupt.set(true);
    let response = exchange(&host, post(&host, "ide.source", body.clone(), &headers));
    let value: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(value["event"]["result"]["outcome"]["kind"], "error");
    assert_eq!(
        value["event"]["result"]["outcome"]["category"],
        "invalid_response"
    );
    let newer = inspect(&host, &cookie, &csrf, &epoch, "workspace")
        .replace("\"revision\":1", "\"revision\":3");
    assert!(exchange(&host, newer).starts_with("HTTP/1.1 200"));
    let before = reads.get();
    assert!(exchange(&host, post(&host, "ide.source", body, &headers)).starts_with("HTTP/1.1 401"));
    assert_eq!(reads.get(), before);
}
#[test]
fn public_registrar_is_effect_free_and_must_freeze() {
    let f = Files::new();
    let mut c = config(&f);
    c.assets = f.0.join("absent");
    let group = register_host("ui", c).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    assert!(factory.create_with_ports(BTreeMap::new()).is_err());
}

#[test]
fn configured_host_resources_open_only_at_factory_creation() {
    let files = Files::new();
    for (config, error) in [
        (
            HostConfig {
                cooked_replay_archive: Some(files.0.join("absent-archive")),
                ..config(&files)
            },
            "cooked replay archive root",
        ),
        (
            HostConfig {
                chat: Some(forge_portal_web::ChatConfig {
                    endpoint: "127.0.0.1:1".parse().unwrap(),
                    token_file: files.0.join("absent-chat-token"),
                    workspace_persistence: false,
                    async_dispatch: false,
                    mail_enabled: false,
                    mail_archive_enabled: false,
                }),
                ..config(&files)
            },
            "invalid chat token file",
        ),
        (
            HostConfig {
                studio: Some(forge_portal_web::StudioConfig {
                    endpoint: "127.0.0.1:1".parse().unwrap(),
                    token_file: files.0.join("absent-studio-token"),
                    preview_origin: "https://preview.example.test".into(),
                }),
                ..config(&files)
            },
            "invalid chat token file",
        ),
        (
            HostConfig {
                work: Some(forge_portal_web::WorkConfig {
                    endpoint: "127.0.0.1:1".parse().unwrap(),
                    token_file: files.0.join("absent-work-token"),
                    allowed_projects: vec!["coding-only".into()],
                    allowed_profiles: vec!["agy-plan-v1".into()],
                    allowed_modes: vec![forge_portal_web::WorkMode::Plan],
                    mcp_presence: None,
                }),
                ..config(&files)
            },
            "invalid chat token file",
        ),
        (
            HostConfig {
                usage: Some(forge_portal_web::UsageConfig {
                    endpoint: "127.0.0.1:1".parse().unwrap(),
                    token_file: files.0.join("absent-usage-token"),
                    allowed_projects: vec!["coding-only".into()],
                    allowed_profiles: vec!["agy-plan-v1".into()],
                }),
                ..config(&files)
            },
            "invalid chat token file",
        ),
    ] {
        let (_, factory) = Registry::new()
            .register(register_host("ui", config).unwrap())
            .unwrap()
            .freeze()
            .unwrap()
            .into_factories();
        let ports = BTreeMap::from([(
            "lab".into(),
            Box::new(Fake(Rc::new(Cell::new(0)))) as Box<dyn InspectionPort>,
        )]);
        assert!(matches!(
            factory.create_with_ports(ports),
            Err(HostError::Configuration(actual)) if actual == error
        ));
    }
}
#[test]
fn public_origin_requires_canonical_https_and_keeps_loopback_binding() {
    let f = Files::new();
    for invalid in [
        "",
        "http://portal.example.com",
        "https://",
        "https://Portal.example.com",
        "https://portal.example.com/",
        "https://portal.example.com/path",
        "https://portal.example.com?query",
        "https://portal.example.com#fragment",
        "https://user@portal.example.com",
        "https://portal.example.com:443",
        "https://portal.example.com:0443",
        "https://portal.example.com:08443",
        "https://portal.example.com:0",
        "https://portal.example.com:65536",
        "https://portal.example.com:+8443",
        "https://portal.example.com:8443:80",
        "https://portal.example.com.",
        "https://portal..example.com",
        "https://-portal.example.com",
        "https://portal-.example.com",
        "https://portal_example.com",
        "https://127.0.0.1",
        "https://[::1]",
        "https://portal.example.com\r\nHost: evil.example",
    ] {
        let mut c = config(&f);
        c.public_origin = Some(invalid.into());
        assert!(register_host("ui", c).is_err(), "accepted {invalid:?}");
    }
    let mut c = config(&f);
    c.public_origin = Some(format!("https://{}.example.com", "a".repeat(64)));
    assert!(register_host("ui", c).is_err());
    let mut c = config(&f);
    c.public_origin = Some("https://portal.example.com".into());
    c.bind = "0.0.0.0:8787".parse().unwrap();
    assert!(register_host("ui", c).is_err());
}
#[test]
fn public_origin_rejects_browser_numeric_hosts_without_rejecting_dns_digits() {
    let f = Files::new();
    for invalid in [
        "https://2130706433",
        "https://2130706433:8443",
        "https://0x7f000001",
        "https://0X7F000001",
        "https://127.1",
        "https://0177.0.0.1",
        "https://0x7f.0.0.1",
        "https://0",
        "https://00",
        "https://09",
        "https://0x",
        "https://4294967296",
        "https://0xffffffffffffffffffffffffffff",
        "https://portal.123",
        "https://portal.09",
        "https://portal.0x",
        "https://portal.0xface",
    ] {
        let mut c = config(&f);
        c.public_origin = Some(invalid.into());
        assert!(register_host("ui", c).is_err(), "accepted {invalid:?}");
    }
    for valid in [
        "https://portal.thedevex.com",
        "https://node123.example.com",
        "https://123.example.com",
        "https://0x7f000001.example.com",
        "https://portal.xn--p1ai",
        "https://portal.example.com:8443",
        "https://portal.0xg",
    ] {
        let mut c = config(&f);
        c.public_origin = Some(valid.into());
        assert!(register_host("ui", c).is_ok(), "rejected {valid:?}");
    }
}
#[test]
fn https_origin_uses_secure_cookie_and_preserves_session_csrf_project_admission() {
    let f = Files::new();
    for origin in [
        "https://portal.example.com",
        "https://portal.example.com:8443",
    ] {
        let mut c = config(&f);
        c.public_origin = Some(origin.into());
        let (h, calls) = host_with_config(c);
        assert_eq!(h.origin(), origin);
        assert!(h.local_addr().unwrap().ip().is_loopback());
        assert!(exchange(
            &h,
            inspect(&h, "forge_ui=wrong", "wrong", "wrong", "workspace")
        )
        .starts_with("HTTP/1.1 401"));
        let (cookie, csrf, epoch) = paired(&h);
        for request in [
            inspect(&h, "forge_ui=wrong", &csrf, &epoch, "workspace"),
            inspect(&h, &cookie, "wrong", &epoch, "workspace"),
            inspect(&h, &cookie, &csrf, "wrong", "workspace"),
            inspect(&h, &cookie, &csrf, &epoch, "private"),
        ] {
            assert!(exchange(&h, request).starts_with("HTTP/1.1 401"));
        }
        assert_eq!(calls.get(), 0);
        assert!(
            exchange(&h, inspect(&h, &cookie, &csrf, &epoch, "workspace"))
                .starts_with("HTTP/1.1 200")
        );
        assert_eq!(calls.get(), 1);
        assert!(exchange(
            &h,
            post(
                &h,
                "ui.session.resume",
                json!({"kind":"resume","request_id":"request-1"}),
                &format!("Cookie: {cookie}\r\n")
            )
        )
        .starts_with("HTTP/1.1 200"));
        assert_eq!(calls.get(), 1);
    }
}
#[test]
fn https_origin_rejects_wrong_authority_origin_and_forwarded_header_spoofing() {
    let f = Files::new();
    let mut c = config(&f);
    c.public_origin = Some("https://portal.example.com".into());
    let (h, calls) = host_with_config(c);
    let request = post(
        &h,
        "ui.session.open",
        json!({"kind":"pair","request_id":"request-1","code":h.pairing_code().unwrap()}),
        "",
    );
    for invalid in [
        request.replace(
            "Host: portal.example.com",
            &format!("Host: {}", h.local_addr().unwrap()),
        ),
        request.replace(
            "Host: portal.example.com",
            "Host: evil.example\r\nX-Forwarded-Host: portal.example.com",
        ),
        request.replace(
            "Origin: https://portal.example.com",
            "Origin: http://portal.example.com\r\nX-Forwarded-Proto: https",
        ),
        request.replace(
            "Origin: https://portal.example.com",
            "Origin: https://evil.example\r\nForwarded: proto=https;host=portal.example.com",
        ),
        request.replace(
            "Origin: https://portal.example.com",
            "Origin: https://portal.example.com:443",
        ),
    ] {
        assert!(exchange(&h, invalid).starts_with("HTTP/1.1 400"));
    }
    assert_eq!(calls.get(), 0);
    assert!(h.pairing_code().is_some());
    assert!(exchange(
        &h,
        "GET / HTTP/1.1\r\nHost: portal.example.com\r\n\r\n".into()
    )
    .starts_with("HTTP/1.1 200"));
    assert!(exchange(&h, request).starts_with("HTTP/1.1 200"));
}
#[test]
fn startup_file_loads_explicit_https_origin_and_old_config_remains_local() {
    let f = Files::new();
    fs::write(f.0.join("client.der"), [1]).unwrap();
    fs::write(f.0.join("client.key.der"), [1]).unwrap();
    fs::write(f.0.join("ca.der"), [1]).unwrap();
    let path = f.0.join("host.json");
    let mut value = json!({
        "bind":"127.0.0.1:0", "assets":f.0,
        "credentials":{"chain":["client.der"],"key":"client.key.der","roots":["ca.der"]},
        "nodes":[{"key":"lab","label":"Lab","projects":["workspace"],
            "address":"127.0.0.1:7443","server_name":"localhost","node":"node","incarnation":"host"}]
    });
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let old_config = forge_portal_web::load_config(&path).unwrap();
    assert!(old_config.public_origin.is_none());
    assert!(old_config.alternate_cooked_assets.is_none());
    assert!(old_config.work.is_none());
    assert!(old_config.nodes[0].write_projects.is_empty());
    value["nodes"][0]["write_projects"] = json!(["workspace"]);
    value["public_origin"] = json!("https://portal.example.com");
    value["work"] = json!({"endpoint":"127.0.0.1:18081","token_file":"work.token",
        "allowed_projects":["coding-only"],"allowed_profiles":["agy-plan-v1"],"allowed_modes":["plan"]});
    value["alternate_cooked_assets"] = json!("pinned-cooked-assets");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let configured = forge_portal_web::load_config(&path).unwrap();
    assert_eq!(configured.nodes[0].write_projects, ["workspace"]);
    assert_eq!(configured.work.unwrap().token_file, f.0.join("work.token"));
    assert_eq!(
        configured.alternate_cooked_assets,
        Some(f.0.join("pinned-cooked-assets"))
    );
    assert_eq!(
        configured.public_origin.as_deref(),
        Some("https://portal.example.com")
    );
    assert_eq!(
        forge_portal_web::load_config(&path).unwrap().session_auth,
        SessionAuth::Pairing
    );
    value["session_auth"] = json!("trusted_proxy");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(
        forge_portal_web::load_config(&path).unwrap().session_auth,
        SessionAuth::TrustedProxy
    );
    value["session_auth"] = json!("from_header");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(forge_portal_web::load_config(&path).is_err());
    value["session_auth"] = json!("trusted_proxy");
    value["public_origin"] = json!("http://portal.example.com");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(forge_portal_web::load_config(&path).is_err());
}
#[test]
fn trusted_proxy_mode_requires_explicit_https_origin_and_loopback() {
    let f = Files::new();
    let mut c = config(&f);
    c.session_auth = SessionAuth::TrustedProxy;
    assert!(register_host("ui", c.clone()).is_err());
    c.public_origin = Some("https://portal.example.com".into());
    assert!(register_host("ui", c.clone()).is_ok());
    c.bind = "0.0.0.0:8787".parse().unwrap();
    assert!(register_host("ui", c).is_err());
}
#[test]
fn trusted_proxy_resume_establishes_session_without_pairing_and_preserves_active_clients() {
    let f = Files::new();
    let mut c = config(&f);
    c.session_auth = SessionAuth::TrustedProxy;
    c.public_origin = Some("https://portal.example.com".into());
    let (h, calls) = host_with_config(c);
    assert!(h.pairing_code().is_none());
    assert!(exchange(
        &h,
        post(
            &h,
            "ui.session.open",
            json!({"kind":"pair","request_id":"request-1","code":"unused"}),
            ""
        )
    )
    .starts_with("HTTP/1.1 401"));
    assert!(exchange(
        &h,
        inspect(&h, "forge_ui=wrong", "wrong", "wrong", "workspace")
    )
    .starts_with("HTTP/1.1 401"));
    let (cookie, csrf, epoch) = resumed(&h, None);
    assert_eq!(
        resumed(&h, None),
        (cookie.clone(), csrf.clone(), epoch.clone())
    );
    assert_eq!(
        resumed(&h, Some("forge_ui=wrong")),
        (cookie.clone(), csrf.clone(), epoch.clone())
    );
    assert_eq!(
        resumed(&h, Some(&cookie)),
        (cookie.clone(), csrf.clone(), epoch.clone())
    );
    for request in [
        inspect(&h, "forge_ui=wrong", &csrf, &epoch, "workspace"),
        inspect(&h, &cookie, "wrong", &epoch, "workspace"),
        inspect(&h, &cookie, &csrf, "wrong", "workspace"),
        inspect(&h, &cookie, &csrf, &epoch, "private"),
        inspect(&h, &cookie, &csrf, &epoch, "workspace")
            .replace("Forge-Target-Node: node", "Forge-Target-Node: other"),
    ] {
        assert!(!exchange(&h, request).starts_with("HTTP/1.1 200"));
    }
    assert_eq!(calls.get(), 0);
    assert!(
        exchange(&h, inspect(&h, &cookie, &csrf, &epoch, "workspace")).starts_with("HTTP/1.1 200")
    );
    assert_eq!(calls.get(), 1);
    assert!(h.pairing_code().is_none());
}
#[test]
fn trusted_proxy_expired_resume_rotates_credentials_without_manual_pairing() {
    let f = Files::new();
    let mut c = config(&f);
    c.session_auth = SessionAuth::TrustedProxy;
    c.public_origin = Some("https://portal.example.com".into());
    c.limits.session_ttl = Duration::from_millis(80);
    let (h, calls) = host_with_config(c);
    let (old_cookie, old_csrf, old_epoch) = resumed(&h, None);
    thread::sleep(Duration::from_millis(160));
    assert!(exchange(
        &h,
        inspect(&h, &old_cookie, &old_csrf, &old_epoch, "workspace")
    )
    .starts_with("HTTP/1.1 401"));
    let (cookie, csrf, epoch) = resumed(&h, Some(&old_cookie));
    assert_ne!(cookie, old_cookie);
    assert_ne!(csrf, old_csrf);
    assert_ne!(epoch, old_epoch);
    assert!(exchange(
        &h,
        inspect(&h, &old_cookie, &old_csrf, &old_epoch, "workspace")
    )
    .starts_with("HTTP/1.1 401"));
    assert_eq!(calls.get(), 0);
    assert!(
        exchange(&h, inspect(&h, &cookie, &csrf, &epoch, "workspace")).starts_with("HTTP/1.1 200")
    );
    assert_eq!(calls.get(), 1);
}
#[test]
fn trusted_proxy_resume_keeps_origin_checks_and_headers_cannot_enable_mode() {
    let f = Files::new();
    let mut c = config(&f);
    c.public_origin = Some("https://portal.example.com".into());
    let (default_host, _) = host_with_config(c.clone());
    let forwarded = "Cf-Access-Jwt-Assertion: fake\r\nX-Forwarded-Proto: https\r\nX-Forwarded-Host: portal.example.com\r\n";
    assert!(exchange(
        &default_host,
        post(
            &default_host,
            "ui.session.resume",
            json!({"kind":"resume","request_id":"request-1"}),
            forwarded
        )
    )
    .starts_with("HTTP/1.1 401"));
    assert!(default_host.pairing_code().is_some());
    c.session_auth = SessionAuth::TrustedProxy;
    let (h, calls) = host_with_config(c);
    let request = post(
        &h,
        "ui.session.resume",
        json!({"kind":"resume","request_id":"request-1"}),
        forwarded,
    );
    for invalid in [
        request.replace(
            "Origin: https://portal.example.com",
            "Origin: https://evil.example",
        ),
        request.replace(
            "Host: portal.example.com\r\nOrigin",
            "Host: evil.example\r\nOrigin",
        ),
    ] {
        let response = exchange(&h, invalid);
        assert!(response.starts_with("HTTP/1.1 400"));
        assert!(!response.contains("Set-Cookie:"));
    }
    assert!(exchange(&h, request).starts_with("HTTP/1.1 200"));
    assert_eq!(calls.get(), 0);
}
#[test]
fn pair_resume_inspect_use_public_port_once_and_filtered_catalog() {
    let f = Files::new();
    let (h, calls) = host(&f);
    let (cookie, csrf, epoch) = paired(&h);
    let r = exchange(&h, inspect(&h, &cookie, &csrf, &epoch, "workspace"));
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(r.contains("\"entries\""));
    assert_eq!(calls.get(), 1);
    let r = exchange(
        &h,
        post(
            &h,
            "ui.session.resume",
            json!({"kind":"resume","request_id":"request-1"}),
            &format!("Cookie: {cookie}\r\n"),
        ),
    );
    assert!(r.starts_with("HTTP/1.1 200"));
    assert!(r.contains(&epoch));
    assert_eq!(calls.get(), 1);
    assert!(h.pairing_code().is_none());
}
#[test]
fn denied_alias_csrf_epoch_and_header_mismatch_never_call_port() {
    let f = Files::new();
    let (h, calls) = host(&f);
    let (cookie, csrf, epoch) = paired(&h);
    for request in [
        inspect(&h, &cookie, "wrong", &epoch, "workspace"),
        inspect(&h, &cookie, &csrf, "wrong", "workspace"),
        inspect(&h, &cookie, &csrf, &epoch, "private"),
        inspect(&h, &cookie, &csrf, &epoch, "workspace")
            .replace("Forge-Target-Node: node", "Forge-Target-Node: other"),
    ] {
        let r = exchange(&h, request);
        assert!(!r.starts_with("HTTP/1.1 200"), "{r}");
    }
    assert_eq!(calls.get(), 0);
}
#[test]
fn wrong_origin_host_duplicate_headers_and_method_fail_closed() {
    let f = Files::new();
    let (h, calls) = host(&f);
    let body = json!({"kind":"pair","request_id":"request-1","code":h.pairing_code().unwrap()});
    let good = post(&h, "ui.session.open", body, "");
    for request in [
        good.replace(
            &format!("Origin: {}", h.origin()),
            "Origin: http://evil.example",
        ),
        good.replace(
            &format!("Host: {}", h.local_addr().unwrap()),
            "Host: evil.example",
        ),
        good.replace("Content-Type:", "Host: duplicated\r\nContent-Type:"),
        good.replace(
            "Content-Type:",
            "Transfer-Encoding: chunked\r\nContent-Type:",
        ),
        good.clone() + "GET / HTTP/1.1\r\n\r\n",
    ] {
        let r = exchange(&h, request);
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
    }
    let r = exchange(
        &h,
        format!(
            "GET /forge/v1/dispatch HTTP/1.1\r\nHost: {}\r\n\r\n",
            h.local_addr().unwrap()
        ),
    );
    assert!(r.starts_with("HTTP/1.1 405"));
    assert!(r.contains("Allow: POST"));
    assert_eq!(calls.get(), 0);
    assert!(h.pairing_code().is_some());
}

#[test]
fn workspace_checkpoint_requires_session_csrf_origin_and_a_bounded_body() {
    let files = Files::new();
    let (host, calls) = host(&files);
    let (cookie, csrf, _) = paired(&host);
    let restore = json!({"operation":"restore","tab":"a".repeat(32),"preserve_chat":true});
    let good = workspace_post(&host, &restore, Some((&cookie, &csrf)));
    for (request, status) in [
        (workspace_post(&host, &restore, None), 401),
        (
            workspace_post(&host, &restore, Some(("forge_ui=wrong", &csrf))),
            401,
        ),
        (
            workspace_post(&host, &restore, Some((&cookie, "wrong"))),
            401,
        ),
        (good.replace(&format!("Forge-CSRF: {csrf}\r\n"), ""), 401),
        (
            good.replace(
                &format!("Origin: {}", host.origin()),
                "Origin: https://different.example",
            ),
            400,
        ),
        (
            good.replace(&format!("Origin: {}\r\n", host.origin()), ""),
            400,
        ),
        (
            workspace_post(
                &host,
                &json!({"operation":"restore","tab":"A".repeat(32)}),
                Some((&cookie, &csrf)),
            ),
            400,
        ),
    ] {
        let reply = exchange(&host, request);
        assert!(reply.starts_with(&format!("HTTP/1.1 {status} ")), "{reply}");
        assert!(reply.contains("\r\nCache-Control: no-store\r\n"));
    }

    // An oversized Content-Length is rejected before the host waits for its body.
    let (headers, _) = good.split_once("\r\n\r\n").unwrap();
    let oversized = headers.replace(
        &format!("Content-Length: {}", restore.to_string().len()),
        &format!("Content-Length: {}", 2 * 1024 * 1024 + 1),
    ) + "\r\n\r\n";
    assert!(exchange(&host, oversized).starts_with("HTTP/1.1 413 "));

    let loaded = workspace_reply(&host, restore, (&cookie, &csrf));
    assert!(loaded["lease"]
        .as_str()
        .is_some_and(|lease| !lease.is_empty()));
    assert_eq!(loaded["snapshot"], Value::Null);
    assert_eq!(calls.get(), 0);
}

#[test]
fn workspace_checkpoint_isolates_tabs_and_keeps_the_newest_revision_across_resume() {
    let files = Files::new();
    let mut settings = config(&files);
    settings.public_origin = Some("https://portal.example.com".into());
    settings.session_auth = SessionAuth::TrustedProxy;
    let (host, calls) = host_with_config(settings);
    let (cookie, csrf, epoch) = resumed(&host, None);
    let auth = (cookie.as_str(), csrf.as_str());
    let first_tab = "a".repeat(32);
    let second_tab = "b".repeat(32);
    let restore = |tab: &str| json!({"operation":"restore","tab":tab,"preserve_chat":true});
    let save = |tab: &str, lease: &str, revision: u32, snapshot: &Value| json!({"operation":"save","tab":tab,"lease":lease,"revision":revision,"snapshot":snapshot,"preserve_chat":true});

    let first = workspace_reply(&host, restore(&first_tab), auth);
    let first_lease = first["lease"].as_str().unwrap();
    assert_eq!(first["snapshot"], Value::Null);
    let mut latest = workspace_snapshot("Newest draft in first tab");
    let long_conversation = json!({"messages":[
        {"role":"user","content":"p".repeat(2048)},
        {"role":"assistant","content":"a".repeat(4096)},
        {"role":"user","content":"f".repeat(1024)},
        {"role":"assistant","content":"b".repeat(4096)}
    ],"draft":""});
    latest["chat"]["conversations"]
        .as_array_mut()
        .unwrap()
        .extend([
            long_conversation.clone(),
            long_conversation.clone(),
            long_conversation,
        ]);
    assert!(latest.to_string().len() > HostLimits::default().request_bytes);
    latest["workbench_open"] = true.into();
    let mut older = latest.clone();
    older["workbench_open"] = false.into();
    for (revision, snapshot) in [(2, &latest), (1, &older), (2, &older)] {
        assert_eq!(
            workspace_reply(
                &host,
                save(&first_tab, first_lease, revision, snapshot),
                auth
            ),
            json!({})
        );
    }

    let second = workspace_reply(&host, restore(&second_tab), auth);
    let second_lease = second["lease"].as_str().unwrap();
    assert_eq!(second["snapshot"], Value::Null);
    assert_ne!(second_lease, first_lease);
    let cross_tab = save(&second_tab, first_lease, 3, &older);
    assert!(
        exchange(&host, workspace_post(&host, &cross_tab, Some(auth))).starts_with("HTTP/1.1 401 ")
    );
    let other = workspace_snapshot("Second tab draft");
    assert_eq!(
        workspace_reply(&host, save(&second_tab, second_lease, 1, &other), auth),
        json!({})
    );

    assert_eq!(
        resumed(&host, Some(&cookie)),
        (cookie.clone(), csrf.clone(), epoch)
    );
    let reloaded = workspace_reply(&host, restore(&first_tab), auth);
    let new_lease = reloaded["lease"].as_str().unwrap();
    assert_ne!(new_lease, first_lease);
    assert_eq!(reloaded["snapshot"], latest);
    let delayed = save(&first_tab, first_lease, u32::MAX, &older);
    assert!(
        exchange(&host, workspace_post(&host, &delayed, Some(auth))).starts_with("HTTP/1.1 401 ")
    );
    let mut invalid = latest.clone();
    invalid["chat"]["selected"] = 7.into();
    let invalid = save(&first_tab, new_lease, 1, &invalid);
    assert!(
        exchange(&host, workspace_post(&host, &invalid, Some(auth))).starts_with("HTTP/1.1 400 ")
    );
    assert_eq!(
        workspace_reply(&host, restore(&first_tab), auth)["snapshot"],
        latest
    );
    assert_eq!(
        workspace_reply(&host, restore(&second_tab), auth)["snapshot"],
        other
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn pairing_is_one_use_and_attempts_bounded() {
    let f = Files::new();
    let (h, _) = host(&f);
    let code = h.pairing_code().unwrap();
    for _ in 0..20 {
        assert!(exchange(
            &h,
            post(
                &h,
                "ui.session.open",
                json!({"kind":"pair","request_id":"request-1","code":"wrong"}),
                ""
            )
        )
        .starts_with("HTTP/1.1 401"));
    }
    assert!(exchange(
        &h,
        post(
            &h,
            "ui.session.open",
            json!({"kind":"pair","request_id":"request-1","code":code}),
            ""
        )
    )
    .starts_with("HTTP/1.1 401"));
}
