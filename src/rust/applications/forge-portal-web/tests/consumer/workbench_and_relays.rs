#[test]
fn write_grants_require_distinct_readable_aliases() {
    let files = Files::new();
    let mut settings = config(&files);
    for grants in [
        vec!["unknown".into()],
        vec!["workspace".into(), "workspace".into()],
    ] {
        settings.nodes[0].write_projects = grants;
        assert!(settings.validate().is_err());
    }
}

#[cfg(unix)]
#[test]
fn portal_authoring_opt_ins() {
    use forge_scene::bdd::{ensure, verify, Steps};
    #[derive(Default)]
    struct World {
        enabled: bool,
        advertised: Option<Value>,
        writes: usize,
        status: Vec<u16>,
    }
    let steps = Steps::new()
        .given("the session can edit the workspace", |w: &mut World, _| {
            w.enabled = true;
            Ok(())
        })
        .given("the session can only inspect the workspace", |_, _| Ok(()))
        .when("the author saves a verified document", |w, _| {
            (w.advertised, w.writes) = exercise_document_write(w.enabled);
            Ok(())
        })
        .then(
            "the catalog advertises managed writes and the change can be undone",
            |w, _| {
                ensure(
                    w.advertised == Some(json!(["workspace"])) && w.writes == 2,
                    "expected grant, save and undo",
                )
            },
        )
        .then(
            "the capability is absent and no remote write occurs",
            |w, _| {
                ensure(
                    w.advertised.is_none() && w.writes == 0,
                    "read-only session has write access",
                )
            },
        )
        .given("the host can relay Studio requests", |w, _| {
            w.enabled = true;
            Ok(())
        })
        .given("the host can only serve the IDE", |_, _| Ok(()))
        .when("the author visits Studio", |w, _| {
            use std::os::unix::fs::PermissionsExt;
            let files = Files::new();
            let mut settings = config(&files);
            if w.enabled {
                let token_file = files.0.join("studio.token");
                fs::write(&token_file, "0123456789abcdef".repeat(4)).unwrap();
                fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
                settings.studio = Some(forge_portal_web::StudioConfig {
                    endpoint: "127.0.0.1:1".parse().unwrap(),
                    token_file,
                    preview_origin: "https://preview.example.invalid".into(),
                });
            }
            let (host, _) = host_with_config(settings);
            for path in [
                "/studio",
                "/studio/",
                "/studio/worker.js",
                "/studio/main.js",
                "/studio/style.css",
            ] {
                let response = exchange(
                    &host,
                    format!(
                        "GET {path} HTTP/1.1\r\nHost: {}\r\n\r\n",
                        host.local_addr().unwrap()
                    ),
                );
                w.status
                    .push(response.split_whitespace().nth(1).unwrap().parse().unwrap());
                if w.enabled && path == "/studio" {
                    ensure(
                        response.contains("class=\"fg-brand-link\" href=\"/home\""),
                        "missing Studio header",
                    )?;
                }
            }
            Ok(())
        })
        .then("the Studio page and worker are available", |w, _| {
            ensure(w.status == [200; 5], "missing Studio assets")
        })
        .then("the Studio mount returns not found", |w, _| {
            ensure(w.status == [404; 5], "Studio exposed")
        });
    verify(include_str!("authoring.feature"), &steps).unwrap();
}

fn exercise_document_write(enabled: bool) -> (Option<Value>, usize) {
    use forge_ide::managed_edit::{
        ManagedCommand, ManagedResponse, ManagedRevision, WriteIntent, WriteOutcome, WriteReceipt,
    };

    struct WritePort {
        reads: Rc<Cell<usize>>,
        writes: Rc<Cell<usize>>,
    }
    impl InspectionPort for WritePort {
        fn inspect(&self, r: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
            SourcePort {
                reads: Rc::clone(&self.reads),
                corrupt: Rc::new(Cell::new(false)),
            }
            .inspect(r)
        }
        fn source(
            &self,
            r: forge_ide::remote_source::RemoteSourceInput,
        ) -> Result<forge_ide::remote_source::SourceReply, RemoteError> {
            SourcePort {
                reads: Rc::clone(&self.reads),
                corrupt: Rc::new(Cell::new(false)),
            }
            .source(r)
        }
        fn managed_write(
            &self,
            input: forge_remote_https::managed_write::ManagedCall,
        ) -> Result<forge_remote_https::managed_write::ManagedReply, RemoteError> {
            assert_eq!(
                input.request.header.route().destination(),
                "ide.managed_write"
            );
            assert_eq!(input.request.header.route().version(), 1);
            let header = (&input.request.header).into();
            let payload = match input.request.payload.command {
                ManagedCommand::BaseRevision { digest, .. } => {
                    let revision: ManagedRevision = serde_json::from_value(json!({
                        "device": 1,
                        "inode": 2,
                        "digest": digest
                    }))
                    .unwrap();
                    ManagedResponse::BaseRevision { revision }
                }
                ManagedCommand::Execute { request } => {
                    self.writes.set(self.writes.get() + 1);
                    let outcome = match request.intent {
                        WriteIntent::Apply { replacement, .. } => WriteOutcome::Applied {
                            digest: forge_ide::source::digest(replacement.as_bytes()),
                        },
                        WriteIntent::Undo { .. } => WriteOutcome::Reverted {
                            digest: forge_ide::source::digest(b"exact caf\xc3\xa9 <script> text\n"),
                        },
                    };
                    ManagedResponse::Receipt {
                        receipt: WriteReceipt {
                            operation: request.operation,
                            outcome,
                            undo_until_unix_ms: Some(9_000_000_000_000),
                        },
                    }
                }
                ManagedCommand::Status { .. } => ManagedResponse::Status { receipt: None },
            };
            Ok(forge_remote_https::managed_write::ManagedReply {
                responder: input.target,
                response: Response { header, payload },
            })
        }
    }

    let files = Files::new();
    let reads = Rc::new(Cell::new(0));
    let writes = Rc::new(Cell::new(0));
    let mut settings = config(&files);
    if enabled {
        settings.nodes[0].write_projects.push("workspace".into());
    }
    let ((), factory) = Registry::new()
        .register(register_host("write-host", settings).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let host = factory
        .create_with_ports(BTreeMap::from([(
            "lab".into(),
            Box::new(WritePort {
                reads: Rc::clone(&reads),
                writes: Rc::clone(&writes),
            }) as Box<dyn InspectionPort>,
        )]))
        .unwrap();
    let response = pair_response(&host);
    let pairing: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    let advertised = pairing["event"]["catalog"]["nodes"][0]
        .get("ide.managed_write@1")
        .cloned();
    let (cookie, csrf, epoch) = session_values(&host, &response);
    let auth = format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\n");
    assert!(
        exchange(&host, inspect(&host, &cookie, &csrf, &epoch, "workspace"))
            .starts_with("HTTP/1.1 200")
    );
    let original = "exact café <script> text\n";
    let digest = format!("{:x}", Sha256::digest(original.as_bytes()));

    // Legacy Apply proposal intent is rejected cleanly without touching the port.
    let apply = json!({
        "kind": "edit_write",
        "request": {
            "request_id": "request-1",
            "operation": "op-apply",
            "intent": {"kind": "apply", "proposal_id": "stale-proposal"}
        }
    });
    let apply_resp = exchange(&host, post(&host, "ide.edit_write", apply, &auth));
    assert!(apply_resp.starts_with("HTTP/1.1 200"), "{apply_resp}");
    let apply_json: Value =
        serde_json::from_str(apply_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(apply_json["event"]["outcome"], json!({"kind": "rejected"}));
    assert_eq!(writes.get(), 0);

    // Direct Workbench SaveDocument and Undo execute through managed_write.
    let save = json!({
        "kind": "edit_write",
        "request": {
            "request_id": "request-1",
            "operation": "op-save-1",
            "intent": {
                "kind": "save_document",
                "file": {
                    "report": {"session_epoch": epoch, "revision": 1, "request_id": "request-1"},
                    "node_key": "lab",
                    "project": "workspace",
                    "entry": 1,
                    "sha256": digest,
                    "byte_start": 0,
                    "byte_end": original.len()
                },
                "text": "updated line\n"
            }
        }
    });
    let save_resp = exchange(&host, post(&host, "ide.edit_write", save, &auth));
    assert!(save_resp.starts_with("HTTP/1.1 200"), "{save_resp}");
    let save_json: Value =
        serde_json::from_str(save_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
    if !enabled {
        assert_eq!(save_json["event"]["outcome"]["kind"], "rejected");
        assert_eq!(reads.get(), 0);
        return (advertised, writes.get());
    }
    assert_eq!(save_json["event"]["outcome"]["kind"], "applied");
    assert_eq!(writes.get(), 1);

    let undo = json!({
        "kind": "edit_write",
        "request": {
            "request_id": "request-1",
            "operation": "op-undo-1",
            "intent": {"kind": "undo", "applied_operation": "op-save-1"}
        }
    });
    let undo_resp = exchange(&host, post(&host, "ide.edit_write", undo, &auth));
    assert!(undo_resp.starts_with("HTTP/1.1 200"), "{undo_resp}");
    let undo_json: Value =
        serde_json::from_str(undo_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(undo_json["event"]["outcome"]["kind"], "reverted");
    assert_eq!(writes.get(), 2);
    (advertised, writes.get())
}

#[cfg(unix)]
#[test]
fn studio_catalog_uses_the_private_relay_and_filters_project_grants() {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let token = "0123456789abcdef".repeat(4);
    let token_file = files.0.join("studio.token");
    fs::write(&token_file, &token).unwrap();
    fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
    let mut settings = config(&files);
    settings.studio = Some(forge_portal_web::StudioConfig {
        endpoint: upstream.local_addr().unwrap(),
        token_file,
        preview_origin: "https://preview.example.invalid".into(),
    });
    let (host, _) = host_with_config(settings);
    let (cookie, csrf, _) = paired(&host);
    let auth = format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\n");
    let list = json!({"kind":"game_project_list","request_id":"request-1"});
    assert!(
        exchange(&host, post(&host, "game.project.list", list.clone(), ""))
            .starts_with("HTTP/1.1 401")
    );
    let denied = json!({"kind":"game_project_get","request_id":"request-1",
                        "project":{"node":"lab","project":"unapproved"}});
    assert!(
        exchange(&host, post(&host, "game.project.get", denied, &auth)).starts_with("HTTP/1.1 401")
    );
    let worker = thread::spawn(move || {
        let (mut stream, _) = upstream.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = BufReader::new(&mut stream);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        assert_eq!(line, "POST /v1/dispatch HTTP/1.1\r\n");
        let mut headers = BTreeMap::new();
        loop {
            line.clear();
            assert_ne!(request.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.trim_end().split_once(": ").unwrap();
            headers.insert(name.to_ascii_lowercase(), value.to_owned());
        }
        assert_eq!(headers["authorization"], format!("Bearer {token}"));
        assert_eq!(headers["forge-destination"], "game.project.list");
        assert_eq!(headers["forge-request-id"], "request-1");
        assert!(!headers.contains_key("cookie"));
        let mut body = vec![0; headers["content-length"].parse().unwrap()];
        request.read_exact(&mut body).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["kind"],
            "game_project_list"
        );
        let revision = "a".repeat(40);
        let reply = json!({"kind":"game_projects_listed","request_id":"request-1","projects":[
            {"node":"lab","project":"workspace","revision":revision,"profiles":["static-web"]},
            {"node":"lab","project":"unapproved","revision":revision,"profiles":["static-web"]}
        ]})
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
    });
    let response = exchange(&host, post(&host, "game.project.list", list, &auth));
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    let catalog: Value = serde_json::from_str(body).unwrap();
    let projects = catalog["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["project"], "workspace");
    let page = exchange(
        &host,
        format!(
            "GET /studio HTTP/1.1\r\nHost: {}\r\n\r\n",
            host.local_addr().unwrap()
        ),
    );
    assert!(page.contains("id=\"studio-controls\""));
    assert!(page.contains("/studio/main.js"));
    assert!(page.contains("/studio/style.css"));
    assert!(page.contains("data-worker=\"/studio/worker.js\""));
    worker.join().unwrap();
}

/// Direct tests of ChatConfig compatibility and strict catalog schema boundaries.
#[cfg(unix)]
mod manual_mail_archive_boundary {
    use super::*;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    fn settings(files: &Files, upstream: &TcpListener, enabled: bool) -> HostConfig {
        let token_file = files.0.join("owned-archive-runner.token");
        fs::write(&token_file, "ab".repeat(32)).unwrap();
        fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
        // Deliberately omit the property to prove backwards-compatible
        // configuration parsing keeps manual archival off until explicit opt-in.
        let mut chat: forge_portal_web::ChatConfig = serde_json::from_value(json!({
            "endpoint":upstream.local_addr().unwrap(),"token_file":token_file,
            "workspace_persistence":true,"async_dispatch":true,"mail_enabled":true
        }))
        .unwrap();
        assert!(!chat.mail_archive_enabled);
        chat.mail_archive_enabled = enabled;
        let mut config = config(files);
        config.chat = Some(chat);
        config
    }

    fn fixture(enabled: bool) -> (Files, TcpListener, Host, Rc<Cell<usize>>) {
        let files = Files::new();
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        upstream.set_nonblocking(true).unwrap();
        let (host, calls) = host_with_config(settings(&files, &upstream, enabled));
        (files, upstream, host, calls)
    }

    fn no_upstream(upstream: &TcpListener) {
        assert!(
            matches!(upstream.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "rejected admission must not open an upstream connection"
        );
    }

    fn catalog(response: &str) -> Value {
        serde_json::from_str::<Value>(response.split_once("\r\n\r\n").unwrap().1).unwrap()["event"]
            ["catalog"]
            .clone()
    }

    fn pair_catalog(host: &Host) -> (String, String, Value) {
        let response = exchange(
            host,
            post(
                host,
                "ui.session.open",
                json!({
                    "kind":"pair","request_id":"request-1","code":host.pairing_code().unwrap()
                }),
                "",
            ),
        );
        let (cookie, csrf, _) = session_values(host, &response);
        (cookie, csrf, catalog(&response))
    }

    #[test]
    fn inconsistent_archive_config_is_rejected_before_construction() {
        let files = Files::new();
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        upstream.set_nonblocking(true).unwrap();
        let mut settings = config(&files);
        settings.assets = files.0.join("assets-must-not-be-read");
        let token_file = files.0.join("token-must-not-be-read");
        settings.chat = Some(forge_portal_web::ChatConfig {
            endpoint: upstream.local_addr().unwrap(),
            token_file: token_file.clone(),
            workspace_persistence: false,
            async_dispatch: false,
            mail_enabled: false,
            mail_archive_enabled: true,
        });
        assert!(matches!(
            register_host("archive-invalid", settings),
            Err(HostError::Configuration(
                "Mail archive requires mail to be enabled"
            ))
        ));
        assert!(!token_file.exists());
        assert!(!files.0.join("assets-must-not-be-read").exists());
        no_upstream(&upstream);
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LegacyCatalogSchema {
        protocol_version: u16,
        session_epoch: String,
        timeout_ms: u64,
        nodes: Vec<forge_portal_web::protocol::NodeChoice>,
        #[serde(default)]
        chat_history: bool,
        #[serde(default)]
        async_chat: bool,
        #[serde(default)]
        mail_enabled: bool,
        recent_write: Option<forge_portal_web::protocol::ResumableWrite>,
    }

    #[test]
    fn retired_capabilities_stay_disabled_with_legacy_config_and_epoch_rotation() {
        let (_old_files, old_upstream, old_host, _) = fixture(false);
        let (_, _, old_catalog) = pair_catalog(&old_host);
        let legacy: LegacyCatalogSchema = serde_json::from_value(old_catalog).unwrap();
        assert_eq!(legacy.protocol_version, 1);
        assert!(
            !legacy.session_epoch.is_empty() && legacy.timeout_ms > 0 && !legacy.nodes.is_empty()
        );
        assert!(
            !legacy.chat_history
                && !legacy.async_chat
                && !legacy.mail_enabled
                && legacy.recent_write.is_none()
        );
        no_upstream(&old_upstream);

        let files = Files::new();
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        upstream.set_nonblocking(true).unwrap();
        let mut settings = settings(&files, &upstream, true);
        settings.session_auth = SessionAuth::TrustedProxy;
        settings.public_origin = Some("https://portal.example.com".into());
        settings.limits.session_ttl = Duration::from_millis(80);
        let (host, calls) = host_with_config(settings);
        let first = exchange(
            &host,
            post(
                &host,
                "ui.session.resume",
                json!({"kind":"resume","request_id":"request-1"}),
                "",
            ),
        );
        let (cookie, _, epoch) = session_values(&host, &first);
        thread::sleep(Duration::from_millis(160));
        let rotated = exchange(
            &host,
            post(
                &host,
                "ui.session.resume",
                json!({"kind":"resume","request_id":"request-1"}),
                &format!("Cookie: {cookie}\r\n"),
            ),
        );
        let (_, _, next_epoch) = session_values(&host, &rotated);
        assert_ne!(epoch, next_epoch);
        let catalog = catalog(&rotated);
        for retired in [
            "chat_history",
            "async_chat",
            "mail_enabled",
            "mail_archive_enabled",
        ] {
            assert!(
                catalog.get(retired).is_none(),
                "retired capability must not be advertised: {retired}"
            );
        }
        let legacy: LegacyCatalogSchema = serde_json::from_value(catalog.clone()).unwrap();
        assert!(!legacy.chat_history && !legacy.async_chat && !legacy.mail_enabled);
        let current: forge_portal_web::protocol::Catalog = serde_json::from_value(catalog).unwrap();
        assert!(
            !current.chat_history
                && !current.async_chat
                && !current.mail_enabled
                && !current.mail_archive_enabled
        );
        no_upstream(&upstream);
        assert_eq!(calls.get(), 0);
    }
}
