#[test]
fn content_identity_reader_exposes_frozen_protocol_and_only_fixed_diagrams() {
    let files = Files::new();
    let (host, _) = host(&files);
    let address = host.local_addr().unwrap();
    let request = |method: &str, target: &str| {
        exchange(
            &host,
            format!("{method} {target} HTTP/1.1\r\nHost: {address}\r\n\r\n"),
        )
    };
    let index = request("GET", "/design");
    assert!(index.contains("href=\"/design/content-identity\""));
    assert!(!index.contains("<img"));
    for path in ["/design/content-identity", "/design/content-identity/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(response.matches("<h1").count(), 1);
        assert!(response.contains("<h1>Source content and verification identity</h1>"));
        for marker in [
            "native_identity_protocol=content-v2",
            "native_identity_after",
            "legacy-v1",
            "ArtifactManifest.artifact_id",
            "NativeVerificationIdentityFactory",
            "ExternalCandidateIdentityProvider",
            "workflow",
            "exact Git candidate",
        ] {
            assert!(response.contains(marker), "{path}: {marker}");
        }
        assert!(response.contains("aria-label=\"Forge views\""));
        assert!(response.contains("href=\"/design#forge-foundations\" aria-current=\"location\""));
        assert!(response.contains("class=\"docs-breadcrumb\""));
        assert!(response.contains("role=\"region\" aria-label=\"Scrollable report table\""));
        assert!(response.contains("class=\"wireframe wireframe-stage\""));
        assert!(!response.contains("<script"));
        assert!(!response.contains("target=\"_blank\""));
        for name in ["data", "components", "native", "external"] {
            let diagram = format!("/design/content-identity/{name}.svg");
            assert!(response.contains(&format!("src=\"{diagram}\"")));
            assert!(response.contains(&format!("href=\"{diagram}\"")));
        }
        let head = request("HEAD", path);
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.ends_with("\r\n\r\n"));
        assert!(request("POST", path).starts_with("HTTP/1.1 405 Method Not Allowed"));
    }
    for name in ["data", "components", "native", "external"] {
        let response = request("GET", &format!("/design/content-identity/{name}.svg"));
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: image/svg+xml"));
        assert!(response.contains("<svg"));
        assert!(!response.contains("<script"));
    }
    for path in [
        "/design/content-identity/unknown.svg",
        "/design/content-identity/data.mmd",
        "/design/content-identity/work_native_identity.py",
    ] {
        assert!(request("GET", path).starts_with("HTTP/1.1 404 Not Found"));
    }
}

#[test]
fn coding_agent_and_usage_design_readers_serve_only_fixed_pages_and_diagrams() {
    let files = Files::new();
    let (host, _) = host(&files);
    let address = host.local_addr().unwrap();
    let request = |method: &str, target: &str| {
        exchange(
            &host,
            format!("{method} {target} HTTP/1.1\r\nHost: {address}\r\n\r\n"),
        )
    };

    let home = request("GET", "/home");
    assert!(home.starts_with("HTTP/1.1 200 OK"));
    for (href, label) in [
        ("/design/coding-agents", "Coding-agent dispatch design"),
        ("/design/agent-usage", "Agent usage visibility design"),
    ] {
        assert!(home.contains(&format!("href=\"{href}\"")), "{href}");
        assert!(home.contains(&format!("aria-label=\"{label}\"")), "{label}");
    }
    assert!(home.contains("href=\"/agents\""));
    assert!(home.contains("Agents and the source workbench."));
    assert!(!home.contains("Chat, Mail, and the source workbench."));

    let index = request("GET", "/design");
    assert!(index.starts_with("HTTP/1.1 200 OK"));
    assert!(index.contains("href=\"/design/coding-agents\""));
    assert!(index.contains("href=\"/design/agent-usage\""));
    assert!(!index.contains("href=\"/agents\""));
    assert!(!index.contains("<img"));

    struct DesignReaderCase {
        path: &'static str,
        heading: &'static str,
        cross_link: &'static str,
        source_url: &'static str,
        markers: &'static [&'static str],
        diagrams: &'static [&'static str],
    }
    let pages = [
        DesignReaderCase {
            path: "/design/coding-agents",
            heading: "Coding-agent dispatch",
            cross_link: "/design/agent-usage",
            source_url: "https://github.com/roachmaster/homelab/blob/main/docs/proposals/forge-coding-agent-dispatch.md",
            markers: &[
                "<strong>Implemented; activation is deployment controlled.</strong>",
                "generation_token_limit: null",
                "awaiting_review",
                "needs_reconcile",
                "coding_reconciliation_receipts",
                "Muse through PostgreSQL",
                "ExternalReviewContextProvider",
                "one 50-event page",
                "external-agent-workflow.md",
            ],
            diagrams: &[
                "/design/coding-agents/ownership.svg",
                "/design/coding-agents/lifecycle.svg",
                "/design/coding-agents/completion.svg",
                "/design/coding-agents/takeover.svg",
            ],
        },
        DesignReaderCase {
            path: "/design/agent-usage",
            heading: "Agent usage and token limits",
            cross_link: "/design/coding-agents",
            source_url: "https://github.com/roachmaster/homelab/blob/main/docs/proposals/forge-agent-usage.md",
            markers: &[
                "<strong>Implemented; activation is deployment controlled.</strong>",
                "generation_token_limit: null",
                "codex-cli 0.160.0",
                "agy 1.5.12",
                "Forge-observed jobs",
                "unsupported_headless",
                "Static design illustration only:",
            ],
            diagrams: &[
                "/design/agent-usage/providers.svg",
                "/design/agent-usage/collection.svg",
            ],
        },
    ];

    for DesignReaderCase {
        path,
        heading,
        cross_link,
        source_url,
        markers,
        diagrams,
    } in pages
    {
        for target in [path.to_owned(), format!("{path}/")] {
            let response = request("GET", &target);
            assert!(response.starts_with("HTTP/1.1 200 OK"), "{target}");
            assert!(response.contains("Content-Type: text/html; charset=utf-8"));
            assert!(response.contains("Content-Security-Policy:"));
            assert_eq!(response.matches("<h1").count(), 1, "{target}");
            assert!(
                response.contains(&format!("<h1>{heading}</h1>")),
                "{target}"
            );
            assert!(
                response.contains(&format!("href=\"{cross_link}\"")),
                "{target}"
            );
            assert!(
                response.contains(&format!("href=\"{source_url}\"")),
                "{target}"
            );
            assert!(response.contains("class=\"wireframe-stage\""), "{target}");
            assert!(response.contains("loading=\"lazy\""), "{target}");
            assert!(response.contains("aria-label=\"Forge views\""), "{target}");
            assert!(
                response.contains("aria-label=\"Design topics\""),
                "{target}"
            );
            assert!(
                response.contains("href=\"/design#forge-foundations\" aria-current=\"location\""),
                "{target}"
            );
            assert!(response.contains("class=\"docs-breadcrumb\""), "{target}");
            assert!(response.contains("href=\"/design/docs.css\""), "{target}");
            assert!(
                response.contains("class=\"wordmark return-link\" href=\"/home\""),
                "{target}"
            );
            for href in ["/#agents", "/#workbench", "/home", "/design"] {
                assert!(
                    response.contains(&format!("href=\"{href}\"")),
                    "{target}: {href}"
                );
            }
            assert!(response.contains(">Agents</a>"), "{target}");
            assert!(!response.contains("href=\"/#mail\""), "{target}");
            for marker in markers {
                assert!(response.contains(marker), "{target}: {marker}");
            }
            for diagram in diagrams {
                assert!(
                    response.contains(&format!("src=\"{diagram}\"")),
                    "{target}: {diagram}"
                );
                assert!(
                    response.contains(&format!("href=\"{diagram}\"")),
                    "{target}: {diagram}"
                );
            }
            assert!(!response.contains("<script"), "{target}");
            assert!(!response.contains("target=\"_blank\""), "{target}");

            let head = request("HEAD", &target);
            assert!(head.starts_with("HTTP/1.1 200 OK"), "{target}");
            assert!(head.ends_with("\r\n\r\n"), "{target}");
            assert!(
                request("POST", &target).starts_with("HTTP/1.1 405 Method Not Allowed"),
                "{target}"
            );
        }
    }

    for svg in [
        "/design/coding-agents/ownership.svg",
        "/design/coding-agents/lifecycle.svg",
        "/design/coding-agents/completion.svg",
        "/design/coding-agents/takeover.svg",
        "/design/agent-usage/providers.svg",
        "/design/agent-usage/collection.svg",
    ] {
        let get = request("GET", svg);
        assert!(get.starts_with("HTTP/1.1 200 OK"), "{svg}");
        assert!(get.contains("Content-Type: image/svg+xml"), "{svg}");
        assert!(get.contains("Content-Security-Policy:"), "{svg}");
        let body = get.split_once("\r\n\r\n").unwrap().1.trim();
        assert!(body.starts_with("<svg"), "{svg}");
        assert!(body.ends_with("</svg>"), "{svg}");

        let head = request("HEAD", svg);
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{svg}");
        assert!(head.contains("Content-Type: image/svg+xml"), "{svg}");
        assert!(head.contains("Content-Security-Policy:"), "{svg}");
        assert!(head.ends_with("\r\n\r\n"), "{svg}");

        assert!(
            request("POST", svg).starts_with("HTTP/1.1 405 Method Not Allowed"),
            "{svg}"
        );
    }

    for missing in [
        "/design/coding-agents/unknown",
        "/design/coding-agents/ownership.mmd",
        "/design/agent-usage/unknown",
        "/design/agent-usage/providers.mmd",
    ] {
        assert!(
            request("GET", missing).starts_with("HTTP/1.1 404 Not Found"),
            "{missing}"
        );
    }
}

#[test]
fn host_error_display_names_each_failure_exactly() {
    use std::io;
    assert_eq!(
        HostError::Configuration("invalid limits").to_string(),
        "invalid UI host configuration: invalid limits"
    );
    assert_eq!(
        HostError::Io(io::ErrorKind::NotFound).to_string(),
        "UI host I/O failed: NotFound"
    );
    assert_eq!(
        HostError::Assembly.to_string(),
        "UI host dependency construction failed"
    );
    assert_eq!(HostError::Limit.to_string(), "UI host limit exceeded");
    assert_eq!(
        HostError::InvalidReport.to_string(),
        "invalid report projection"
    );
    assert_eq!(
        HostError::Entropy.to_string(),
        "operating-system randomness unavailable"
    );
    assert_eq!(
        HostError::from(io::Error::new(io::ErrorKind::PermissionDenied, "denied")).to_string(),
        "UI host I/O failed: PermissionDenied"
    );
}

#[test]
fn default_host_limits_are_exact_and_boundaries_are_enforced() {
    let limits = HostLimits::default();
    assert_eq!(limits.request_bytes, 32_768);
    assert_eq!(limits.response_bytes, 8 * 1024 * 1024);
    assert_eq!(limits.request_timeout, Duration::from_secs(5));
    assert_eq!(limits.pairing_ttl, Duration::from_secs(300));
    assert_eq!(limits.session_ttl, Duration::from_secs(1800));
    let f = Files::new();
    let bad = |mutate: fn(&mut HostLimits)| {
        let mut c = config(&f);
        mutate(&mut c.limits);
        assert!(matches!(
            c.validate(),
            Err(HostError::Configuration("invalid limits"))
        ));
    };
    bad(|l| l.request_bytes = 255);
    bad(|l| l.request_bytes = 65_537);
    bad(|l| l.response_bytes = 1023);
    bad(|l| l.response_bytes = 8 * 1024 * 1024 + 1);
    bad(|l| l.request_timeout = Duration::from_millis(99));
    bad(|l| l.request_timeout = Duration::from_secs(31));
    bad(|l| l.pairing_ttl = Duration::from_secs(0));
    bad(|l| l.pairing_ttl = Duration::from_secs(601));
    bad(|l| l.session_ttl = Duration::from_secs(0));
    bad(|l| l.session_ttl = Duration::from_secs(3601));
    let good = |mutate: fn(&mut HostLimits)| {
        let mut c = config(&f);
        mutate(&mut c.limits);
        assert!(c.validate().is_ok());
    };
    good(|l| l.request_bytes = 256);
    good(|l| l.request_bytes = 65_536);
    good(|l| l.response_bytes = 1024);
    good(|l| l.response_bytes = 8 * 1024 * 1024);
    good(|l| l.request_timeout = Duration::from_millis(100));
    good(|l| l.request_timeout = Duration::from_secs(30));
    good(|l| l.pairing_ttl = Duration::from_secs(600));
    good(|l| l.session_ttl = Duration::from_secs(3600));
}

#[test]
fn host_config_validation_names_each_failure_exactly() {
    let f = Files::new();
    let mut c = config(&f);
    c.bind = "192.0.2.1:0".parse().unwrap();
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: loopback bind and absolute asset directory required"
    );
    let mut c = config(&f);
    c.assets = PathBuf::from("relative/assets");
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: loopback bind and absolute asset directory required"
    );
    let mut c = config(&f);
    c.nodes.clear();
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: invalid limits"
    );
    let mut c = config(&f);
    c.nodes.push(c.nodes[0].clone());
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: node key, label or projects"
    );
    let mut c = config(&f);
    c.nodes[0].projects = vec!["../escape".into()];
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: project alias"
    );
    let mut c = config(&f);
    c.nodes[0].projects = vec!["workspace".into(), "workspace".into()];
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: project alias"
    );
    let mut c = config(&f);
    c.session_auth = SessionAuth::TrustedProxy;
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: trusted proxy sessions require an explicit HTTPS public origin"
    );
    let mut c = config(&f);
    c.public_origin = Some("http://portal.example".into());
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: canonical HTTPS public origin required"
    );
    let mut c = config(&f);
    c.alternate_cooked_assets = Some(PathBuf::from("relative/cooked"));
    assert_eq!(
        c.validate().unwrap_err().to_string(),
        "invalid UI host configuration: absolute alternate cooked asset directory required"
    );
}

#[test]
fn repeated_static_asset_requests_produce_identical_responses() {
    let f = Files::new();
    let (first, _) = host(&f);
    let (second, _) = host(&f);
    let get = |h: &Host| {
        exchange(
            h,
            format!(
                "GET /main.js HTTP/1.1\r\nHost: {}\r\n\r\n",
                h.local_addr().unwrap()
            ),
        )
    };
    let first_response = get(&first);
    let second_response = get(&second);
    assert!(first_response.starts_with("HTTP/1.1 200"));
    assert_eq!(first_response, second_response);
    assert!(first_response.ends_with("test-only asset"));
}
