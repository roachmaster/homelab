//! Serve browser requests through the installed worker pool and registered portal session owner.
use super::*;
use forge_clients::access::AccessVerifier;
use forge_scene::bdd::{ensure, verify, Steps};
use std::sync::atomic::Ordering;

#[derive(Default)]
struct Origin {
    files: Option<Files>,
    host: Option<Host>,
    inspections: Option<Rc<Cell<usize>>>,
    fixture: Value,
    replies: Vec<String>,
}

impl Origin {
    fn open(&mut self, _: &[String]) -> Result<(), String> {
        self.fixture = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/cloudflare-access.json"
        ))
        .unwrap();
        let files = Files::new();
        let mut settings = config(&files);
        let mut policy = self.fixture["policy"].clone();
        policy["operator_subject"] = json!("human-fixture");
        let path = files.0.join("access-policy");
        fs::write(&path, policy.to_string()).unwrap();
        settings.access = Some(AccessVerifier::load(&path)?);
        settings.public_origin = Some("https://portal.fixture".into());
        settings.session_auth = SessionAuth::TrustedProxy;
        let (h, calls) = host_with_config(settings);
        self.files = Some(files);
        self.host = Some(h);
        self.inspections = Some(calls);
        Ok(())
    }

    fn serve(&mut self, cases: &[(&str, &[&str])]) {
        let h = self.host.as_ref().unwrap();
        let requests: Vec<_> = cases
            .iter()
            .map(|(path, assertions)| {
                let mut headers = String::new();
                for name in *assertions {
                    headers.push_str("Cf-Access-Jwt-Assertion: ");
                    headers.push_str(self.fixture[*name].as_str().unwrap_or("forged"));
                    headers.push_str("\r\n");
                }
                if *path == "resume" {
                    post(
                        h,
                        "ui.session.resume",
                        json!({"kind":"resume","request_id":"request-1"}),
                        &headers,
                    )
                } else {
                    format!("GET {path} HTTP/1.1\r\nHost: portal.fixture\r\n{headers}\r\n")
                }
            })
            .collect();
        let address = h.local_addr().unwrap();
        let stop = AtomicBool::new(false);
        struct End<'a>(&'a AtomicBool);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        self.replies = thread::scope(|scope| {
            let end = End(&stop);
            let visitor = scope.spawn(move || {
                let _end = end;
                requests
                    .into_iter()
                    .map(|r| {
                        let mut socket = TcpStream::connect(address).unwrap();
                        socket
                            .set_read_timeout(Some(Duration::from_secs(3)))
                            .unwrap();
                        socket.write_all(r.as_bytes()).unwrap();
                        let mut result = String::new();
                        socket.read_to_string(&mut result).unwrap();
                        result
                    })
                    .collect()
            });
            h.serve(&stop).unwrap();
            visitor.join().unwrap()
        });
    }
}

#[test]
fn connector_portal_browser_session_admission() {
    let steps = Steps::<Origin>::new()
        .given(
            "the connector can select the configured portal origin",
            Origin::open,
        )
        .when(
            "it receives a request for the portal from Cloudflare",
            |w, _| {
                w.serve(&[
                    ("/healthz", &[]),
                    ("/style.css", &["person"]),
                    ("resume", &["person"]),
                ]);
                Ok(())
            },
        )
        .then(
            "Forge Portal receives the browser request with its trusted caller context",
            |w, _| {
                let session = &w.replies[2];
                ensure(
                    w.replies[0].ends_with(r#"{"status":"ok"}"#)
                        && w.replies[1].starts_with("HTTP/1.1 200")
                        && w.replies[1].ends_with("test-only asset")
                        && session.starts_with("HTTP/1.1 200")
                        && session.contains("Set-Cookie: forge_ui=")
                        && session.contains("Secure")
                        && session.contains("session_epoch"),
                    "admitted browser did not reach the portal session owner",
                )
            },
        )
        .given(
            "Forge Portal can verify the identity attached to an incoming request",
            Origin::open,
        )
        .when(
            "the identity is missing, invalid, or meant for another application",
            |w, _| {
                w.serve(&[
                    ("resume", &[]),
                    ("resume", &["forged"]),
                    ("resume", &["wrong_app"]),
                    ("resume", &["service"]),
                    ("/style.css", &[]),
                    ("resume", &["person", "person"]),
                ]);
                Ok(())
            },
        )
        .then(
            "the browser receives an authentication failure before a portal session starts",
            |w, _| {
                ensure(
                    w.replies.len() == 6
                        && w.replies[..5].iter().all(|r| {
                            r.starts_with("HTTP/1.1 403") && r.contains("ingress_identity_required")
                        })
                        && w.replies[5].starts_with("HTTP/1.1 400")
                        && w.replies
                            .iter()
                            .all(|r| !r.contains("Set-Cookie") && !r.contains("session_epoch"))
                        && w.inspections.as_ref().unwrap().get() == 0,
                    "untrusted origin started a session or served protected content",
                )
            },
        );
    assert_eq!(
        verify(
            include_str!(
                "../../../../authoring/forge-scene/features/forge_edge_connector_portal.feature"
            ),
            &steps
        )
        .unwrap()
        .scenarios,
        2
    );
}
