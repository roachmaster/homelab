#[test]
fn static_assets_are_whitelisted_hashed_and_have_security_headers() {
    let f = Files::new();
    let (h, _) = host(&f);
    let r = exchange(
        &h,
        format!(
            "GET / HTTP/1.1\r\nHost: {}\r\n\r\n",
            h.local_addr().unwrap()
        ),
    );
    assert!(r.starts_with("HTTP/1.1 200"));
    assert!(r.contains("Content-Security-Policy:"));
    assert!(r.contains("nosniff"));
    assert!(!r.contains("session_epoch"));
    let r = exchange(
        &h,
        format!(
            "GET /../manifest.json HTTP/1.1\r\nHost: {}\r\n\r\n",
            h.local_addr().unwrap()
        ),
    );
    assert!(r.starts_with("HTTP/1.1 404"));
    fs::write(f.0.join("main.js"), b"modified").unwrap();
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

#[test]
fn portal_home_serves_the_fixed_script_free_landing_page() {
    let files = Files::new();
    let (host, _) = host(&files);
    let address = host.local_addr().unwrap();
    let request = |method: &str, target: &str| {
        exchange(
            &host,
            format!("{method} {target} HTTP/1.1\r\nHost: {address}\r\n\r\n"),
        )
    };

    for path in ["/home", "/home/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Content-Security-Policy:"));
        assert!(!response.contains("Set-Cookie:"));
        assert!(response.contains("<h1>Forge portal</h1>"));
        assert!(response.contains("href=\"/design/home.css\""));
        assert!(response.contains("id=\"home-tools\""));
        assert!(response.contains("id=\"home-docs\""));
        assert!(response.contains("home-character-feature"));
        assert!(response.contains("class=\"home-footer\""));
        assert!(response.contains("aria-label=\"GitHub\""));
        assert!(!response.contains("Back to Forge"));
        for (destination, label) in [
            ("/", "Open Forge IDE"),
            ("/design", "Browse design docs"),
            ("/design/characters", "Explore Scout character creation"),
            ("/", "Forge IDE"),
            ("/studio", "Forge Studio"),
            ("/playtest", "Room One playtest"),
            ("/design/forge-providers", "Forge plug-and-play"),
            ("/design#forge-foundations", "Forge foundations"),
            ("/design#chat-and-mail", "Conversation storage"),
            ("/design#game-development", "Game development"),
            (
                "/design#wireframes-and-workspace",
                "Wireframes &amp; IDE screens",
            ),
            (
                "https://github.com/roachmaster/homelab",
                "Homelab on GitHub",
            ),
        ] {
            assert!(
                response.contains(&format!("href=\"{destination}\"")),
                "{destination}"
            );
            assert!(
                response.contains(&format!("aria-label=\"{label}\"")),
                "{label}"
            );
        }
        assert!(!response.contains("<script"));
        assert!(!response.contains("target=\"_blank\""));

        let head = request("HEAD", path);
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.ends_with("\r\n\r\n"));

        let post = request("POST", path);
        assert!(post.starts_with("HTTP/1.1 405 Method Not Allowed"));
        assert!(post.contains("\r\nAllow: GET, HEAD\r\n"));
    }

    let stylesheet = request("GET", "/design/home.css");
    assert!(stylesheet.starts_with("HTTP/1.1 200 OK"));
    assert!(stylesheet.contains("Content-Type: text/css; charset=utf-8"));
    assert!(stylesheet.contains(".home-primary"));
    assert!(request("GET", "/home/unknown").starts_with("HTTP/1.1 404 Not Found"));
    assert!(request("GET", "/design").contains("href=\"/home\""));
    for path in [
        "/home",
        "/design",
        "/design/implementation",
        "/design/characters",
        "/design/forge-providers",
        "/playtest",
    ] {
        let response = request("GET", path);
        let header = response
            .split_once("<header class=\"site-header\">")
            .unwrap()
            .1
            .split_once("</header>")
            .unwrap()
            .0;
        assert!(
            header.contains("class=\"wordmark return-link\" href=\"/home\""),
            "{path}"
        );
    }
    let studio_page = request("GET", "/studio");
    let studio_header = studio_page
        .split_once("<header class=\"fg-header\">")
        .unwrap()
        .1
        .split_once("</header>")
        .unwrap()
        .0;
    assert!(studio_header.contains("class=\"fg-brand-link\" href=\"/home\""));
}

#[test]
fn design_reference_serves_only_the_fixed_documents_and_images() {
    let f = Files::new();
    let (h, _) = host(&f);
    let request = |method: &str, target: &str| {
        exchange(
            &h,
            format!(
                "{method} {target} HTTP/1.1\r\nHost: {}\r\n\r\n",
                h.local_addr().unwrap()
            ),
        )
    };
    for path in ["/design", "/design/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Content-Security-Policy:"));
        assert!(response.contains("Forge IDE design"));
        assert!(response.contains("href=\"/design/index.css\""));
        assert!(response.contains("href=\"/design/implementation\""));
        assert!(response.contains("href=\"/design/characters\""));
        assert!(response.contains("href=\"/design/forge-providers\""));
        assert!(response.contains("href=\"/design/chat-dispatch\""));
        assert!(response.contains("href=\"/design/mail\""));
        assert!(response.contains("href=\"/design/game-studio\""));
        assert!(response.contains("href=\"/design/game-physics\""));
        assert!(response.contains("href=\"/design/game-asset-pipeline\""));
        assert!(response.contains("href=\"/design/forge-workers\""));
        assert!(response.contains("href=\"/design/agent-feedback-loop\""));
        assert!(response.contains("href=\"/playtest\""));
        for href in [
            "/design/previous-chats",
            "/design/wireframes#phone",
            "/design/wireframes#desktop",
            "/design/workspace",
        ] {
            assert!(response.contains(&format!("href=\"{href}\"")));
        }
        assert!(response.contains("aria-label=\"Forge views\""));
        assert!(response.contains("aria-label=\"Design topics\""));
        assert!(response.contains("href=\"/design/docs.css\""));
        assert!(!response.contains("id=\"previous-chat-menu\""));
        assert!(!response.contains("<img"));
        assert!(!response.contains("<script"));
        assert!(!response.contains("target=\"_blank\""));
    }
    assert!(request("GET", "/design/style.css").contains("Content-Type: text/css; charset=utf-8"));
    assert!(request("GET", "/design/index.css").contains("Content-Type: text/css; charset=utf-8"));
    assert!(request("GET", "/design/docs.css").contains("Content-Type: text/css; charset=utf-8"));
    for (path, heading, marker) in [
        (
            "/design/autonomous-agents",
            "Autonomous agent workflow",
            "Configure an author and an independent reviewer",
        ),
        (
            "/design/agent-feedback-loop",
            "Agent feedback and repair",
            "Authorizing automatic repair never grants automatic approval",
        ),
        (
            "/design/characters",
            "Scout character creation",
            "src=\"/design/characters/",
        ),
        (
            "/design/implementation",
            "Current Forge implementation",
            "class=\"implementation-report\"",
        ),
        (
            "/design/previous-chats",
            "Previous chats",
            "id=\"previous-chat-menu\"",
        ),
        (
            "/design/wireframes",
            "IDE wireframes",
            "class=\"wireframe-stage\"",
        ),
        (
            "/design/workspace",
            "Workspace data flow",
            "Workspace recovery",
        ),
    ] {
        for target in [path.to_owned(), format!("{path}/")] {
            let response = request("GET", &target);
            assert!(response.starts_with("HTTP/1.1 200 OK"));
            assert!(response.contains("Content-Type: text/html; charset=utf-8"));
            assert!(response.contains("Content-Security-Policy:"));
            assert!(response.contains("<h1") && response.contains(&format!(">{heading}</h1>")));
            assert!(response.contains(marker));
            assert!(response.contains("aria-label=\"Forge views\""));
            assert!(response.contains("aria-label=\"Design topics\""));
            assert!(response.contains("href=\"/design/docs.css\""));
            assert!(!response.contains("target=\"_blank\""));
            for href in ["/#agents", "/#workbench", "/home", "/design"] {
                assert!(response.contains(&format!("href=\"{href}\"")));
            }
            assert!(response.contains(">Agents</a>"));
            assert!(!response.contains("href=\"/#mail\""));
            assert_eq!(
                response.contains("src=\"/design/previous-chats.js\""),
                path == "/design/previous-chats"
            );
            let head = request("HEAD", &target);
            assert!(head.starts_with("HTTP/1.1 200 OK"));
            assert!(head.ends_with("\r\n\r\n"));
            assert!(request("POST", &target).starts_with("HTTP/1.1 405"));
        }
        assert!(request("GET", &format!("{path}/unknown")).starts_with("HTTP/1.1 404"));
    }
    let asset_request = |method: &str, target: &str| {
        let response = exchange_bytes(
            &h,
            format!(
                "{method} {target} HTTP/1.1\r\nHost: {}\r\n\r\n",
                h.local_addr().unwrap()
            ),
        );
        let split = response
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
            .unwrap()
            + 4;
        (
            String::from_utf8(response[..split].to_vec()).unwrap(),
            response[split..].to_vec(),
        )
    };
    let characters = request("GET", "/design/characters");
    assert!(characters.contains("href=\"/design/characters.css\""));
    assert!(characters.contains("href=\"/design#game-development\""));
    assert_eq!(characters.matches("class=\"character-clip\"").count(), 16);
    assert!(!characters.contains("<script"));
    let characters_css = request("GET", "/design/characters.css");
    assert!(characters_css.starts_with("HTTP/1.1 200 OK"));
    assert!(characters_css.contains("Content-Type: text/css; charset=utf-8"));
    assert!(characters_css.contains("prefers-reduced-motion"));
    for (name, mime) in [
        ("scout-illustrated-idle.svg", "image/svg+xml"),
        ("scout-illustrated-front.svg", "image/svg+xml"),
        ("scout-illustrated-back.svg", "image/svg+xml"),
        ("scout-illustrated-ladder.svg", "image/svg+xml"),
        ("mannequin-idle.png", "image/png"),
        ("pixel-idle.png", "image/png"),
        ("illustrated-sheet.png", "image/png"),
        ("illustrated-manifest.json", "application/json"),
        ("showcase-manifest.json", "application/json"),
    ] {
        let path = format!("/design/characters/{name}");
        let (response, body) = asset_request("GET", &path);
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{name}");
        assert!(
            response.contains(&format!("Content-Type: {mime}")),
            "{name}"
        );
        assert!(response.contains("Content-Security-Policy:"), "{name}");
        if mime == "image/png" {
            assert!(body.starts_with(b"\x89PNG\r\n\x1a\n"), "{name}");
        }
        assert!(request("HEAD", &path).ends_with("\r\n\r\n"));
        assert!(request("POST", &path).starts_with("HTTP/1.1 405"));
    }
    for clip in [
        "idle",
        "walk",
        "crouch",
        "jump",
        "attack",
        "spin",
        "kick",
        "roundhouse_kick",
        "punch",
        "uppercut",
        "roll",
        "ledge_pull_up",
        "rope_climb",
        "ladder_climb",
        "barrel_vault",
        "barrel_jump_off",
    ] {
        for (extension, mime) in [("png", "image/png"), ("gif", "image/gif")] {
            let path = format!("/design/characters/clips/{clip}.{extension}");
            let (response, body) = asset_request("GET", &path);
            assert!(response.starts_with("HTTP/1.1 200 OK"), "{path}");
            assert!(
                response.contains(&format!("Content-Type: {mime}")),
                "{path}"
            );
            if extension == "png" {
                assert!(body.starts_with(b"\x89PNG\r\n\x1a\n"), "{path}");
            } else {
                assert!(
                    body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a"),
                    "{path}"
                );
                assert_eq!(u16::from_le_bytes([body[6], body[7]]), 128, "{path}");
                assert_eq!(u16::from_le_bytes([body[8], body[9]]), 176, "{path}");
            }
        }
    }
    let showcase = request("GET", "/design/characters/showcase-manifest.json");
    let showcase: serde_json::Value =
        serde_json::from_str(showcase.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(showcase["atlas_scale"], 4);
    assert_eq!(showcase["logical_frame_size"], serde_json::json!([32, 44]));
    assert_eq!(showcase["atlas_frame_size"], serde_json::json!([128, 176]));
    assert_eq!(showcase["clip_count"], 16);
    assert_eq!(showcase["frame_count"], 103);
    for path in [
        "/design/characters/build_assets.py",
        "/design/characters/unknown.png",
        "/design/characters/clips/unknown.gif",
        "/design/characters/../assets.rs",
    ] {
        assert!(request("GET", path).starts_with("HTTP/1.1 404"), "{path}");
    }
    let implementation = request("GET", "/design/implementation");
    assert!(implementation.contains("4,096 context / 1,024 completion"));
    assert!(implementation.contains("no Studio relay configured"));
    assert!(implementation.contains("without managed-write opt-in"));
    assert!(implementation.contains("revision/journal checks"));
    assert!(implementation.contains("<a href=\"/design/chat-history\">Chat history</a>"));
    assert!(!implementation.contains("target=\"_blank\""));
    assert!(!implementation.contains("<script"));
    let preview = request("GET", "/design/previous-chats");
    assert!(preview.contains("Interactive preview"));
    assert!(preview.contains("aria-label=\"Reset preview\""));
    assert!(preview.contains("class=\"state-table\""));
    assert!(preview.contains("<th>State</th>"));
    let history = request("GET", "/design/chat-history");
    assert!(history.contains("href=\"/design/previous-chats\""));
    for path in ["/design/forge-providers", "/design/forge-providers/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Content-Security-Policy:"));
        assert!(response.contains("<h1>Forge plug-and-play</h1>"));
        assert!(response.contains("href=\"/design#forge-foundations\""));
        assert!(!response.contains("<script"));
    }
    assert!(request("GET", "/design/forge-providers/unknown").starts_with("HTTP/1.1 404"));
    assert!(request("GET", "/design/previous-chats.js")
        .contains("Content-Type: text/javascript; charset=utf-8"));
    assert!(
        request("GET", "/design/chat-history").contains("Content-Type: text/html; charset=utf-8")
    );
    assert!(request("GET", "/design/chat-history.css")
        .contains("Content-Type: text/css; charset=utf-8"));
    for path in ["/design/chat-dispatch", "/design/chat-dispatch/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("href=\"/design/chat-dispatch-sequence.svg\""));
    }
    for path in ["/design/mail", "/design/mail/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Retired portal view"));
        assert!(
            response.contains("Saved PostgreSQL Mail threads and backend contracts are preserved.")
        );
        assert!(response.contains("href=\"/#agents\""));
        assert!(!response.contains("href=\"/#mail\""));
        assert!(response.contains("href=\"/design/forge-ide-mail-wireframe.svg\""));
        assert!(response.contains("href=\"/design/mail-dispatch-sequence.svg\""));
    }
    for path in ["/design/game-studio", "/design/game-studio/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Content-Security-Policy:"));
        assert!(response.contains("<h1>Extending Homelab with a Rust Game Engine</h1>"));
        assert!(response.contains("game.build.submit"));
        assert_eq!(response.matches("<table>").count(), 5);
        assert!(response.contains("href=\"/design/game-engine-architecture.svg\""));
        assert!(response.contains("href=\"/design/game-engine-build-sequence.svg\""));
        assert!(response.contains("href=\"/playtest\""));
        assert!(response.contains("href=\"/design/game-physics\""));
        assert!(response
            .contains("href=\"/design/game-asset-pipeline\">Game asset pipeline design</a>"));
        assert!(response.contains("href=\"/design/forge-workers\">Forge worker design</a>"));
        assert!(!response.contains("<script"));
        let head = request("HEAD", path);
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.ends_with("\r\n\r\n"));
    }
    assert!(
        request("GET", "/design/game-studio.css").contains("Content-Type: text/css; charset=utf-8")
    );
    assert!(request("POST", "/design/game-studio").starts_with("HTTP/1.1 405"));
    for path in ["/design/game-physics", "/design/game-physics/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Content-Security-Policy:"));
        assert!(response.contains("<h1>Physics for the Forge Game Runtime</h1>"));
        assert!(response.contains("<strong>Implemented repository slice.</strong>"));
        assert!(response.contains("href=\"/design/game-physics/tick.svg\""));
        assert!(response.contains("href=\"/design/game-physics/animation.svg\""));
        assert!(response.contains("href=\"/design/game-physics/authority.svg\""));
        assert!(response.contains("Collision world and diagnostics"));
        assert!(response.contains("href=\"/design/game-asset-pipeline\""));
        assert!(!response.contains("<script"));
        assert!(!response.contains("target=\"_blank\""));
        let head = request("HEAD", path);
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.ends_with("\r\n\r\n"));
    }
    assert!(request("POST", "/design/game-physics").starts_with("HTTP/1.1 405"));
    for path in [
        "/design/game-asset-pipeline",
        "/design/game-asset-pipeline/",
    ] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Content-Security-Policy:"));
        assert!(response.contains("<h1>Asset Pipeline for the Forge Game Runtime</h1>"));
        assert!(response.contains("<strong>Implemented repository slice.</strong>"));
        assert!(response.contains("href=\"/design/game-studio\""));
        assert!(response.contains("href=\"/design/game-physics\""));
        assert!(response.contains("href=\"/design/game-asset-pipeline/cook.svg\""));
        assert!(response.contains("href=\"/design/game-asset-pipeline/load.svg\""));
        assert!(response.contains("href=\"/design/game-asset-pipeline/contract.svg\""));
        assert!(response.contains("href=\"/design/forge-workers/playtest\""));
        assert!(!response.contains("<script"));
        assert!(!response.contains("target=\"_blank\""));
        let head = request("HEAD", path);
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.ends_with("\r\n\r\n"));
    }
    assert!(request("POST", "/design/game-asset-pipeline").starts_with("HTTP/1.1 405"));
    for (path, heading, diagram, cross_link, detail) in [
        (
            "/design/forge-workers",
            "Forge worker and main-thread ownership",
            "ownership.svg",
            "/design/forge-workers/playtest",
            "<dt>JavaScript I/O workers</dt>",
        ),
        (
            "/design/forge-workers/playtest",
            "Playtest worker flow",
            "playtest.svg",
            "/design/forge-workers",
            "Rust matches the result to pending work, verifies the expected digest",
        ),
        (
            "/design/forge-workers/studio",
            "Studio build worker flow",
            "studio.svg",
            "/design/forge-workers",
            "The durable Studio build service is implemented for the static-web profile.",
        ),
    ] {
        for target in [path.to_owned(), format!("{path}/")] {
            let response = request("GET", &target);
            assert!(response.starts_with("HTTP/1.1 200 OK"));
            assert!(response.contains("Content-Type: text/html; charset=utf-8"));
            assert!(response.contains("Content-Security-Policy:"));
            assert!(response.contains("<h1") && response.contains(&format!(">{heading}</h1>")));
            assert!(response.contains("<strong>Implemented repository slice.</strong>"));
            assert!(response.contains(detail));
            assert!(response.contains(&format!("href=\"/design/forge-workers/{diagram}\"")));
            assert!(response.contains(&format!("href=\"{cross_link}\"")));
            assert!(!response.contains("<script"));
            assert!(!response.contains("target=\"_blank\""));
            let head = request("HEAD", &target);
            assert!(head.starts_with("HTTP/1.1 200 OK"));
            assert!(head.ends_with("\r\n\r\n"));
        }
        assert!(request("POST", path).starts_with("HTTP/1.1 405"));
    }
    let workers = request("GET", "/design/forge-workers");
    assert!(workers.contains("href=\"/design/forge-workers/studio\""));
    for path in [
        "/design/chat-dispatch-sequence.svg",
        "/design/forge-ide-mail-wireframe.svg",
        "/design/mail-dispatch-sequence.svg",
        "/design/game-engine-architecture.svg",
        "/design/game-engine-build-sequence.svg",
        "/design/game-physics/tick.svg",
        "/design/game-physics/animation.svg",
        "/design/game-physics/authority.svg",
        "/design/game-asset-pipeline/cook.svg",
        "/design/game-asset-pipeline/load.svg",
        "/design/game-asset-pipeline/contract.svg",
        "/design/forge-workers/ownership.svg",
        "/design/forge-workers/playtest.svg",
        "/design/forge-workers/studio.svg",
    ] {
        let diagram = request("HEAD", path);
        assert!(diagram.starts_with("HTTP/1.1 200 OK"));
        assert!(diagram.contains("Content-Type: image/svg+xml"));
        assert!(diagram.ends_with("\r\n\r\n"));
    }
    assert!(request("GET", "/design/chat-dispatch-sequence.mmd").starts_with("HTTP/1.1 404"));
    assert!(request("GET", "/design/game-physics/tick.mmd").starts_with("HTTP/1.1 404"));
    assert!(request("GET", "/design/game-asset-pipeline/cook.mmd").starts_with("HTTP/1.1 404"));
    assert!(request("GET", "/design/forge-workers/ownership.mmd").starts_with("HTTP/1.1 404"));
    for path in [
        "/design/forge-ide-chat-desktop.png",
        "/design/forge-ide-chat-phone.png",
        "/design/forge-ide-workbench-desktop.png",
        "/design/forge-ide-workbench-phone.png",
        "/design/forge-ide-workbench-project-options.png",
        "/design/forge-ide-chat-history-phone.png",
        "/design/forge-ide-workbench-explorer-phone.png",
        "/design/forge-ide-mail-inbox-phone.png",
        "/design/forge-ide-mail-thread-phone.png",
        "/design/forge-ide-mail-thread-desktop.png",
        "/design/chat-history-open.png",
        "/design/chat-history-retention.png",
        "/design/chat-history-delete.png",
        "/design/chat-history-expiry.png",
        "/design/forge-ide-mail-wireframe.png",
    ] {
        let response = request("HEAD", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: image/png"));
        assert!(response.ends_with("\r\n\r\n"));
    }
    assert!(request("GET", "/design/manifest.json").starts_with("HTTP/1.1 404 Not Found"));
    assert!(request("POST", "/design").starts_with("HTTP/1.1 405 Method Not Allowed"));
}

#[test]
fn browser_playtest_serves_generated_assets_on_fixed_paths() {
    let f = Files::new();
    let (h, _) = host(&f);
    let request = |method, path| {
        exchange(
            &h,
            format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\n\r\n",
                h.local_addr().unwrap()
            ),
        )
    };
    for path in ["/playtest", "/playtest/"] {
        let response = request("GET", path);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("Content-Security-Policy:"));
        assert!(response.contains("<canvas id=\"playtest-board\""));
        assert!(response.contains("<details id=\"playtest-debug\"><summary>Debug tools</summary>"));
        assert!(response.contains("id=\"playtest-step\""));
        assert!(response.contains("href=\"/design/game-studio\""));
        assert!(response.contains("src=\"/playtest/main.js\""));
        assert!(request("HEAD", path).ends_with("\r\n\r\n"));
    }
    assert!(request("GET", "/playtest/style.css").contains("Content-Type: text/css; charset=utf-8"));
    let script = request("GET", "/playtest/main.js");
    assert!(script.contains("Content-Type: text/javascript; charset=utf-8"));
    assert!(script.contains("requestAnimationFrame"));
    assert!(script.contains("/playtest/assets-worker.js"));
    assert!(!script.contains("await fetch("));
    let worker = request("GET", "/playtest/assets-worker.js");
    assert!(worker.contains("Content-Type: text/javascript; charset=utf-8"));
    assert!(worker.contains("await fetch("));
    assert!(!worker.contains("crypto.subtle"));
    assert!(request("POST", "/playtest/assets-worker.js").starts_with("HTTP/1.1 405"));
    assert!(request("POST", "/playtest").starts_with("HTTP/1.1 405"));
    assert!(request("GET", "/playtest/unknown.js").starts_with("HTTP/1.1 404"));
}

#[test]
fn stale_browser_documents_redirect_to_the_portal() {
    let f = Files::new();
    let (h, _) = host(&f);
    let get = |target, headers| {
        exchange(
            &h,
            format!(
                "GET {target} HTTP/1.1\r\nHost: {}\r\n{headers}\r\n",
                h.local_addr().unwrap()
            ),
        )
    };
    let html = "Accept: text/html,application/xhtml+xml,*/*;q=0.8\r\n";
    let navigation = format!("{html}Sec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: document\r\n");
    for target in [
        "/?old=1",
        "/index.html?old=1",
        "/obsolete-workbench",
        "/cards_seed.md",
    ] {
        let response = get(target, navigation.as_str());
        assert!(response.starts_with("HTTP/1.1 302 Found"));
        assert!(response.contains("\r\nLocation: /\r\n"));
        assert!(response.contains("\r\nCache-Control: no-store\r\n"));
        assert!(!response.contains("Set-Cookie:"));
    }
    assert!(get("/obsolete-workbench", html).starts_with("HTTP/1.1 302 Found"));

    for target in ["/", "/index.html", "/worker.js"] {
        assert!(get(target, navigation.as_str()).starts_with("HTTP/1.1 200 OK"));
    }
    for target in ["/forge/v1/dispatch", "/forge/v1/dispatch/workspace"] {
        let response = get(target, navigation.as_str());
        assert!(response.starts_with("HTTP/1.1 405 Method Not Allowed"));
        assert!(response.contains("\r\nAllow: POST\r\n"));
    }
    for target in [
        "/api/unknown",
        "/forge/v1/dispatch?old=1",
        "/cdn-cgi/access/unknown",
        "//external.invalid",
    ] {
        assert!(get(target, navigation.as_str()).starts_with("HTTP/1.1 404 Not Found"));
    }
    for headers in [
        "Accept: application/json\r\n",
        "Accept: text/html;q=0,application/json\r\n",
        "Accept: text/html\r\nSec-Fetch-Mode: cors\r\nSec-Fetch-Dest: empty\r\n",
        "Accept: text/html\r\nSec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: iframe\r\n",
    ] {
        let response = get("/missing.js", headers);
        assert!(response.starts_with("HTTP/1.1 404 Not Found"));
        assert!(response.ends_with("{\"error\":\"not_found\"}"));
    }
}
