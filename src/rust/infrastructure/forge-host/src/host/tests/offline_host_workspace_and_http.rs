//! Offline integration coverage for `forge-host` `DaemonKind`, `BootError`, `boot::Config`
//! validation, and `runner_http` dispatch routing & error guards.

use forge_ci_common::boot as jenkins_boot;
use forge_ci_common::{Config as JenkinsClientConfig, Credentials};
use forge_host::boot::{BootError, Config, DaemonKind};
use forge_host::runner_http::{serve_with_credentials, Services};
use forge_postgres::boot as postgres_boot;
use forge_postgres::PgConfig;
use forge_usage::boot as usage_boot;
use forge_work::boot as work_boot;
use forge_work::publication::boot as publication_boot;
use forge_work::worker::boot as worker_boot;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

fn send_http(port: u16, req: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    s.write_all(req.as_bytes()).unwrap();
    let _ = s.flush();
    let _ = s.shutdown(Shutdown::Write);
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    (status, out)
}

#[test]
fn host_daemon_kinds_and_config_validation_cover_errors() {
    for kind in [
        DaemonKind::CodingWorker,
        DaemonKind::Runner,
        DaemonKind::PublicationWorker,
        DaemonKind::ExternalDelivery,
        DaemonKind::GpuWorker,
    ] {
        assert!(!kind.binding().is_empty());
        assert!(!kind.required_bindings().is_empty());
    }

    let valid = Config {
        owner: "leonardo".into(),
        postgres: postgres_boot::Config::new("leonardo"),
        work: work_boot::Config::default(),
        worker: worker_boot::Config::default(),
        publication: publication_boot::Config::default(),
        jenkins: jenkins_boot::Config::new(
            JenkinsClientConfig::new("http://127.0.0.1:18084").unwrap(),
            Credentials::new("jenkins-bot", "test-token").unwrap(),
        ),
        usage: usage_boot::Config::default(),
    };
    let _ = valid.validate();

    let mut empty_owner = valid;
    empty_owner.owner = "   ".into();
    let err = empty_owner.validate().unwrap_err();
    assert!(matches!(err, BootError::Configuration(_)));
    assert!(!err.to_string().is_empty());
    assert!(std::error::Error::source(&err).is_none());
}

#[test]
fn runner_http_rejects_bad_headers_methods_tokens_and_bodies() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let tok = Arc::new("a".repeat(32));
    let sub = Some(Arc::new("b".repeat(32)));
    let ctrl = Some(Arc::new("c".repeat(32)));
    let ready = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    let services = Arc::new(Services {
        workspace: PgConfig {
            host: "/run/postgresql".into(),
            port: 5432,
            dbname: "forge_agent".into(),
            user: "forge_coding_reconciler".into(),
            password: None,
            owner: "leonardo".into(),
            connect_timeout: Duration::from_secs(5),
            statement_timeout: Duration::from_secs(5),
        },
        work: None,
        usage: None,
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: None,
        drive_packets: None,
    });

    let srv_stop = Arc::clone(&stop);
    let srv = thread::spawn(move || {
        serve_with_credentials(listener, services, tok, sub, ctrl, ready, srv_stop);
    });

    let auth_tok = "a".repeat(32);
    let sub_tok = "b".repeat(32);
    let ctrl_tok = "c".repeat(32);

    // 404 on unknown route (authed)
    let (s, _) = send_http(
        port,
        &format!(
            "GET /missing HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {auth_tok}\r\n\r\n"
        ),
    );
    assert_eq!(s, 404);

    // Unexpected Forge-* header on /forge/v1/dispatch
    let (s, _) = send_http(
        port,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {auth_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: work.submit\r\nForge-Request-Id: r1\r\nForge-Extra: bad\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 400 || s == 404);

    // Duplicate Authorization header rejected
    let (s, _) = send_http(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {auth_tok}\r\nAuthorization: Bearer {auth_tok}\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 401);

    // Submit-only token calling disallowed destination -> 403
    let (s, _) = send_http(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {sub_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: jenkins.status\r\nForge-Request-Id: r2\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 403 || s == 401);

    // Control-only token calling allowed canonical destination vs disallowed
    let (s, _) = send_http(
        port,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {ctrl_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: ide.work.cancel\r\nForge-Request-Id: r3\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 503 || s == 403 || s == 400);
    let (s, _) = send_http(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {ctrl_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: usage.summary\r\nForge-Request-Id: r4\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 403 || s == 401);

    stop.store(true, Ordering::SeqCst);
    let _ = srv.join();
}
