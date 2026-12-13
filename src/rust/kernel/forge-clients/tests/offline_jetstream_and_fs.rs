//! Offline integration coverage for `forge-clients::jetstream` over a loopback mock NATS/JetStream
//! TCP server (`AsyncNatsDriver` / `JetStreamSession` / `SystemJetStream`) and `forge-clients::fs`.

#[cfg(feature = "jetstream")]
mod jetstream_loopback {
    use forge_clients::jetstream::{
        ConfigureRequest, Credentials, JetStreamSession, PublishRequest, PullClient, PullRequest,
        SystemJetStream, Topology, ADVISORY_STREAM, ORCHESTRATOR_MAX_DELIVER, ORCHESTRATOR_STREAM,
        RELEASE_STREAM, TASK_STREAM, WORKSPACE_STREAM,
    };
    use forge_core::io_client::IoClient;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    fn read_exact_bytes(reader: &mut BufReader<TcpStream>, len: usize) -> std::io::Result<Vec<u8>> {
        let mut buf = vec![0u8; len + 2];
        reader.read_exact(&mut buf)?;
        buf.truncate(len);
        Ok(buf)
    }

    fn stream_cfg_json(name: &str) -> String {
        let (subj, ret, disc, age) = match name {
            TASK_STREAM => (
                r#"["forge.tasks.dispatch.>"]"#,
                "workqueue",
                "new",
                60_000_000_000i64,
            ),
            RELEASE_STREAM => (
                r#"["forge.releases.ready"]"#,
                "limits",
                "old",
                60_000_000_000i64,
            ),
            ADVISORY_STREAM => (
                r#"["$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.*"]"#,
                "workqueue",
                "new",
                0i64,
            ),
            WORKSPACE_STREAM => (
                r#"["forge.workspaces.wake","forge.workspaces.pvc-ready.*","forge.workspaces.pr-ready.*"]"#,
                "limits",
                "old",
                60_000_000_000i64,
            ),
            ORCHESTRATOR_STREAM => (
                r#"["forge.orchestrator.restart.>"]"#,
                "limits",
                "old",
                60_000_000_000i64,
            ),
            _ => (r#"["forge.>"]"#, "limits", "old", 0i64),
        };
        format!(
            concat!(
                r#"{{"type":"io.nats.jetstream.api.v1.stream_info_response","#,
                r#""config":{{"name":"{name}","subjects":{subj},"retention":"{ret}","#,
                r#""max_consumers":-1,"max_msgs":-1,"max_bytes":1048576,"max_age":{age},"#,
                r#""max_msgs_per_subject":-1,"max_msg_size":32768,"discard":"{disc}","#,
                r#""storage":"file","num_replicas":1}},"#,
                r#""created":"2026-01-01T00:00:00Z","#,
                r#""state":{{"messages":0,"bytes":0,"first_seq":1,"#,
                r#""first_ts":"2026-01-01T00:00:00Z","last_seq":0,"#,
                r#""last_ts":"2026-01-01T00:00:00Z","consumer_count":0}}}}"#
            ),
            name = name,
            subj = subj,
            ret = ret,
            disc = disc,
            age = age,
        )
    }

    fn consumer_cfg_json(stream: &str, name: &str) -> String {
        let pvc_filter = name
            .strip_prefix("pvc-ready-")
            .map(|agent| format!("forge.workspaces.pvc-ready.{agent}"));
        let (filter, max_del) = if stream == ADVISORY_STREAM {
            (
                "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.*",
                -1,
            )
        } else if stream == RELEASE_STREAM {
            ("forge.releases.ready", -1)
        } else if stream == WORKSPACE_STREAM {
            (pvc_filter.as_deref().unwrap_or("forge.workspaces.wake"), -1)
        } else if stream == ORCHESTRATOR_STREAM {
            ("forge.orchestrator.restart.>", ORCHESTRATOR_MAX_DELIVER)
        } else {
            ("forge.tasks.dispatch.codex", 5)
        };
        format!(
            concat!(
                r#"{{"type":"io.nats.jetstream.api.v1.consumer_info_response","#,
                r#""stream_name":"{stream}","name":"{name}","created":"2026-01-01T00:00:00Z","#,
                r#""config":{{"durable_name":"{name}","deliver_policy":"all","ack_policy":"explicit","#,
                r#""ack_wait":30000000000,"max_deliver":{max_del},"max_ack_pending":32,"#,
                r#""filter_subject":"{filter}","replay_policy":"instant"}},"#,
                r#""delivered":{{"consumer_seq":0,"stream_seq":0}},"#,
                r#""ack_floor":{{"consumer_seq":0,"stream_seq":0}},"#,
                r#""num_ack_pending":0,"num_redelivered":0,"num_waiting":0,"num_pending":0}}"#
            ),
            stream = stream,
            name = name,
            filter = filter,
            max_del = max_del,
        )
    }

    fn js_reply(subject: &str) -> Vec<u8> {
        if subject == "$JS.API.INFO" {
            return br#"{"type":"io.nats.jetstream.api.v1.account_info_response","memory":0,"storage":0,"streams":0,"consumers":0}"#.to_vec();
        }
        if subject.starts_with("$JS.API.STREAM.INFO.")
            || subject.starts_with("$JS.API.STREAM.CREATE.")
            || subject.starts_with("$JS.API.STREAM.UPDATE.")
        {
            let name = subject.rsplit('.').next().unwrap_or(TASK_STREAM);
            return stream_cfg_json(name).into_bytes();
        }
        if subject.starts_with("$JS.API.CONSUMER.NAMES.") {
            return br#"{"type":"io.nats.jetstream.api.v1.consumer_names_response","total":1,"offset":0,"limit":1024,"consumers":["stale-worker"]}"#.to_vec();
        }
        if let Some(rest) = subject
            .strip_prefix("$JS.API.CONSUMER.INFO.")
            .or_else(|| subject.strip_prefix("$JS.API.CONSUMER.CREATE."))
        {
            let mut parts = rest.split('.');
            let stream = parts.next().unwrap_or(TASK_STREAM);
            let name = parts.next().unwrap_or("codex");
            return consumer_cfg_json(stream, name).into_bytes();
        }
        if subject.starts_with("$JS.API.CONSUMER.DELETE.") {
            return br#"{"type":"io.nats.jetstream.api.v1.consumer_delete_response","success":true}"#.to_vec();
        }
        if subject.starts_with("$JS.API.DIRECT.GET.") {
            return br#"{"type":"io.nats.jetstream.api.v1.stream_msg_get_response","message":{"subject":"forge.tasks.dispatch.codex","seq":7,"data":"","time":"2026-01-01T00:00:00Z","hdrs":"TkFUUy8xLjANCk5hdHMtTXNnLUlkOiBtc2ctNw0KDQo="}}"#.to_vec();
        }
        br#"{"stream":"FORGE_TASKS","seq":1}"#.to_vec()
    }

    fn spawn_mock_nats() -> (u16, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_flag.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let info = format!(
                    "INFO {{\"server_id\":\"MOCK\",\"version\":\"2.10.0\",\"proto\":1,\"git_commit\":\"m\",\"host\":\"127.0.0.1\",\"port\":{port},\"max_payload\":1048576,\"headers\":true,\"jetstream\":true}}\r\n"
                );
                if stream.write_all(info.as_bytes()).is_err() {
                    continue;
                }
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut inbox_sid = "1".to_string();
                while !stop_flag.load(Ordering::Relaxed) {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed == "PING" {
                        let _ = stream.write_all(b"PONG\r\n");
                    } else if let Some(rest) = trimmed.strip_prefix("SUB ") {
                        let parts: Vec<&str> = rest.split_whitespace().collect();
                        if let Some(sid) = parts.last() {
                            inbox_sid = (*sid).to_string();
                        }
                    } else if let Some(rest) = trimmed.strip_prefix("PUB ") {
                        let parts: Vec<&str> = rest.split_whitespace().collect();
                        let subject = parts.first().copied().unwrap_or("");
                        let (reply_to, len) = match parts.len() {
                            2 => (None, parts[1].parse::<usize>().unwrap_or(0)),
                            3 => (Some(parts[1]), parts[2].parse::<usize>().unwrap_or(0)),
                            _ => (None, 0),
                        };
                        let _ = read_exact_bytes(&mut reader, len);
                        if let Some(reply) = reply_to {
                            if subject.starts_with("$JS.API.CONSUMER.MSG.NEXT.") {
                                let hdr = b"NATS/1.0 408 Request Timeout\r\n\r\n";
                                let msg = format!(
                                    "HMSG {reply} {inbox_sid} {} {}\r\n",
                                    hdr.len(),
                                    hdr.len()
                                );
                                let _ = stream.write_all(msg.as_bytes());
                                let _ = stream.write_all(hdr);
                                let _ = stream.write_all(b"\r\n");
                            } else {
                                let payload = js_reply(subject);
                                let hdr = format!("MSG {reply} {inbox_sid} {}\r\n", payload.len());
                                let _ = stream.write_all(hdr.as_bytes());
                                let _ = stream.write_all(&payload);
                                let _ = stream.write_all(b"\r\n");
                            }
                        }
                    } else if let Some(rest) = trimmed.strip_prefix("HPUB ") {
                        let parts: Vec<&str> = rest.split_whitespace().collect();
                        let subject = parts.first().copied().unwrap_or("");
                        let (reply_to, total_len) = match parts.len() {
                            3 => (None, parts[2].parse::<usize>().unwrap_or(0)),
                            4 => (Some(parts[1]), parts[3].parse::<usize>().unwrap_or(0)),
                            _ => (None, 0),
                        };
                        let _ = read_exact_bytes(&mut reader, total_len);
                        if let Some(reply) = reply_to {
                            let payload = js_reply(subject);
                            let hdr = format!("MSG {reply} {inbox_sid} {}\r\n", payload.len());
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(&payload);
                            let _ = stream.write_all(b"\r\n");
                        }
                    }
                    let _ = stream.flush();
                }
            }
        });
        (port, stop, handle)
    }

    #[test]
    fn jetstream_driver_drives_connect_publish_configure_and_pull_over_loopback() {
        let (port, stop, srv) = spawn_mock_nats();
        let endpoint = format!("nats://127.0.0.1:{port}");
        let creds = Credentials {
            username: "forge".into(),
            password: "secret".into(),
        };
        let session = JetStreamSession::connect(&endpoint, creds, "_INBOX.TEST").unwrap();
        session.check_connection().unwrap();
        session.check_streams().unwrap();

        let receipt = session
            .execute(PublishRequest {
                stream: TASK_STREAM.into(),
                subject: "forge.tasks.dispatch.codex".into(),
                message_id: "msg-1".into(),
                payload: br#"{"ok":true}"#.to_vec(),
            })
            .unwrap();
        assert_eq!(receipt.sequence, 1);

        let pulled = PullClient(&session)
            .execute(PullRequest {
                stream: TASK_STREAM,
                consumer: "codex".into(),
                wait: Duration::from_millis(200),
            })
            .unwrap();
        assert!(pulled.is_none());

        let report = SystemJetStream
            .execute(ConfigureRequest {
                endpoint,
                credentials: Credentials {
                    username: "forge".into(),
                    password: "secret".into(),
                },
                topology: Topology {
                    guardian_streams: false,
                    task_max_bytes: 1048576,
                    task_max_deliver: Some(5),
                    task_max_age: Duration::from_secs(60),
                    release_max_bytes: 1048576,
                    release_max_age: Duration::from_secs(60),
                    task_pools: vec!["codex".into()],
                    retire_empty_task_consumers: vec!["stale-worker".into()],
                    release_consumers: vec!["portal".into()],
                    workspace_consumers: vec!["agy".into()],
                },
            })
            .unwrap();
        assert_eq!(report.task_consumers, 1);

        stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", port));
        let _ = srv.join();
    }
}

#[cfg(all(feature = "fs", feature = "test-doubles"))]
#[test]
fn clients_system_and_memory_fs_exercise_all_operations_offline() {
    use forge_clients::fs::{FsConfig, FsRequest, FsResponse, MemoryFsClient, SystemFsClient};
    use forge_core::io_client::IoClient;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("forge-clients-fs-{}-{seq}", std::process::id()));
    let sys = SystemFsClient::new(FsConfig::default());

    let dir = match sys
        .execute(FsRequest::CreateTempDir {
            parent: Some(tmp.clone()),
            prefix: "d".into(),
        })
        .unwrap()
    {
        FsResponse::Path(p) => p,
        _ => panic!("expected Path"),
    };
    let f1 = dir.join("a.txt");
    let f2 = dir.join("b.txt");
    let f3 = dir.join("c.txt");
    sys.execute(FsRequest::WriteBytes {
        path: f1.clone(),
        bytes: b"hi".to_vec(),
    })
    .unwrap();
    sys.execute(FsRequest::AppendBytes {
        path: f1.clone(),
        bytes: b"!".to_vec(),
    })
    .unwrap();
    sys.execute(FsRequest::CopyFile {
        from: f1.clone(),
        to: f2.clone(),
    })
    .unwrap();
    sys.execute(FsRequest::Rename {
        from: f2.clone(),
        to: f3.clone(),
    })
    .unwrap();
    assert_eq!(
        sys.execute(FsRequest::ReadBytes(f3.clone())).unwrap(),
        FsResponse::Bytes(b"hi!".to_vec())
    );
    assert_eq!(
        sys.execute(FsRequest::IsFile(f3.clone())).unwrap(),
        FsResponse::Bool(true)
    );
    assert_eq!(
        sys.execute(FsRequest::IsDir(dir.clone())).unwrap(),
        FsResponse::Bool(true)
    );
    assert_eq!(
        sys.execute(FsRequest::Exists(f3.clone())).unwrap(),
        FsResponse::Bool(true)
    );
    assert_eq!(
        sys.execute(FsRequest::IsSymlink(f3.clone())).unwrap(),
        FsResponse::Bool(false)
    );
    assert_eq!(
        sys.execute(FsRequest::FileLen(f3.clone())).unwrap(),
        FsResponse::Len(3)
    );
    let _ = sys.execute(FsRequest::ListDir(dir.clone())).unwrap();
    let _ = sys
        .execute(FsRequest::WalkFiles {
            root: dir.clone(),
            skip_dirs: vec![],
        })
        .unwrap();
    let cp_dst = tmp.join("cp_dst");
    sys.execute(FsRequest::CopyTreeFollowRoot {
        from: dir.clone(),
        to: cp_dst,
        skip_names: vec![],
    })
    .unwrap();
    let _ = sys
        .execute(FsRequest::FindExecutable("cargo".into()))
        .unwrap();
    let _ = sys
        .execute(FsRequest::FindExecutable("   ".into()))
        .unwrap();
    sys.execute(FsRequest::RemoveFile(f3)).unwrap();
    sys.execute(FsRequest::RemoveDirAll(tmp)).unwrap();

    let mem = MemoryFsClient::new();
    mem.seed_protected_dir("/var/lib/forge");
    mem.seed_dir("/private");
    mem.execute(FsRequest::ReplacePrivateTransfer {
        path: "/private/x".into(),
        bytes: b"secret".to_vec(),
    })
    .unwrap();
    assert_eq!(
        mem.execute(FsRequest::ReadPrivateTransfer {
            path: "/private/x".into(),
            expected_bytes: 6,
        })
        .unwrap(),
        FsResponse::Bytes(b"secret".to_vec())
    );
    let stage = match mem
        .execute(FsRequest::CreateProtectedStaging {
            parent: "/var/lib/forge".into(),
        })
        .unwrap()
    {
        FsResponse::Path(p) => p,
        _ => panic!("expected Path"),
    };
    mem.execute(FsRequest::PublishProtectedReport {
        path: stage.join("r.json"),
        bytes: b"{}".to_vec(),
        max_bytes: 1024,
    })
    .unwrap();
    assert!(mem
        .execute(FsRequest::ConfirmDirectoryPublication(stage))
        .is_ok());
}
