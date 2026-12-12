use crate::dispatch::{
    admit_session_destination, admit_with, parse_dispatch_head, Bridge, BridgeBuilder,
    DispatchBuildError, DispatchConfig, DispatchContext, DispatchReply, DISPATCH_PATH,
    SESSION_OPEN_DESTINATION, SESSION_RESUME_DESTINATION,
};
use crate::http::{Rejection, Request};
use crate::session::{Session, SessionConfig, DEFAULT_COOKIE_NAME, DEFAULT_CSRF_HEADER};
use forge_core::ingress::{AdmissionDenied, Header, Payload, RouteKey};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const TEST_ORIGIN: &str = "http://127.0.0.1:8080";
const ECHO_DESTINATION: &str = "demo.echo";
const TARGETED_DESTINATION: &str = "demo.targeted";

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum DemoCommand {
    Pair { request_id: String, code: String },
    Echo { request_id: String, text: String },
}

#[derive(PartialEq, Eq)]
enum DemoKind {
    Pair,
    Echo,
}

impl Payload for DemoCommand {
    type Kind = DemoKind;

    fn kind(&self) -> DemoKind {
        match self {
            Self::Pair { .. } => DemoKind::Pair,
            Self::Echo { .. } => DemoKind::Echo,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DemoEvent {
    Paired { request_id: String },
    Echoed { request_id: String, text: String },
}

fn dispatch_request(destination: &str, request_id: &str, body: &[u8]) -> Request {
    let mut headers = BTreeMap::new();
    headers.insert("origin".into(), TEST_ORIGIN.into());
    headers.insert("content-type".into(), "application/json".into());
    headers.insert("forge-envelope-version".into(), "1".into());
    headers.insert("forge-contract-version".into(), "1".into());
    headers.insert("forge-destination".into(), destination.into());
    headers.insert("forge-request-id".into(), request_id.into());
    Request {
        method: "POST".into(),
        path: DISPATCH_PATH.into(),
        headers,
        body: body.to_vec(),
    }
}

fn header_for(destination: &str, request_id: &str) -> Header {
    Header::new(RouteKey::new(destination, 1).unwrap(), request_id).unwrap()
}

fn test_context(authenticated: bool, trusted_proxy: bool, csrf_valid: bool) -> DispatchContext {
    DispatchContext {
        authenticated,
        trusted_proxy,
        csrf_valid,
        request_id: "req-1".into(),
        target: None,
        expiry: None,
        deadline: Instant::now() + Duration::from_secs(5),
    }
}

#[test]
fn parse_dispatch_head_enforces_origin_versions_allowlist_and_targets() {
    let config =
        DispatchConfig::new(TEST_ORIGIN, 4096).with_target_destinations(&[TARGETED_DESTINATION]);

    let ok_req = dispatch_request(ECHO_DESTINATION, "req-1", b"{}");
    let head = parse_dispatch_head(&ok_req, &config).expect("valid non-target request");
    assert_eq!(head.destination(), ECHO_DESTINATION);
    assert_eq!(head.request_id(), "req-1");
    assert!(head.target.is_none());
    assert!(head.expiry.is_none());

    let mut wrong_origin = dispatch_request(ECHO_DESTINATION, "req-1", b"{}");
    wrong_origin
        .headers
        .insert("origin".into(), "http://evil.example".into());
    assert_eq!(
        parse_dispatch_head(&wrong_origin, &config),
        Err(Rejection::Invalid)
    );

    let mut wrong_version = dispatch_request(ECHO_DESTINATION, "req-1", b"{}");
    wrong_version
        .headers
        .insert("forge-contract-version".into(), "2".into());
    assert_eq!(
        parse_dispatch_head(&wrong_version, &config),
        Err(Rejection::Invalid)
    );

    let mut unknown_forge = dispatch_request(ECHO_DESTINATION, "req-1", b"{}");
    unknown_forge
        .headers
        .insert("forge-extra".into(), "nope".into());
    assert_eq!(
        parse_dispatch_head(&unknown_forge, &config),
        Err(Rejection::Invalid)
    );

    let mut stray_target = dispatch_request(ECHO_DESTINATION, "req-1", b"{}");
    stray_target
        .headers
        .insert("forge-target-node".into(), "node-a".into());
    assert_eq!(
        parse_dispatch_head(&stray_target, &config),
        Err(Rejection::Invalid)
    );

    let missing_target = dispatch_request(TARGETED_DESTINATION, "req-2", b"{}");
    assert_eq!(
        parse_dispatch_head(&missing_target, &config),
        Err(Rejection::Invalid)
    );

    let mut with_target = dispatch_request(TARGETED_DESTINATION, "req-2", b"{}");
    with_target
        .headers
        .insert("forge-target-node".into(), "node-a".into());
    with_target
        .headers
        .insert("forge-target-incarnation".into(), "inc-1".into());
    with_target
        .headers
        .insert("forge-expires-unix-ms".into(), "1700000000000".into());
    let targeted_head = parse_dispatch_head(&with_target, &config).expect("valid target request");
    assert_eq!(
        targeted_head.target,
        Some(("node-a".into(), "inc-1".into()))
    );
    assert_eq!(targeted_head.expiry, Some(1_700_000_000_000));

    let mut bad_expiry = with_target.clone();
    bad_expiry
        .headers
        .insert("forge-expires-unix-ms".into(), "0123".into());
    assert_eq!(
        parse_dispatch_head(&bad_expiry, &config),
        Err(Rejection::Invalid)
    );

    let mut dup_cookie = dispatch_request(ECHO_DESTINATION, "req-3", b"{}");
    dup_cookie.headers.insert(
        "cookie".into(),
        format!("{DEFAULT_COOKIE_NAME}=a; {DEFAULT_COOKIE_NAME}=b"),
    );
    assert_eq!(
        parse_dispatch_head(&dup_cookie, &config),
        Err(Rejection::Invalid)
    );
}

#[test]
fn admission_helpers_enforce_session_and_csrf_rules() {
    let open = header_for(SESSION_OPEN_DESTINATION, "req-1");
    let resume = header_for(SESSION_RESUME_DESTINATION, "req-2");
    let echo = header_for(ECHO_DESTINATION, "req-3");
    let unknown = header_for("demo.unknown", "req-4");

    assert_eq!(
        admit_session_destination(&open, &test_context(false, false, false)),
        Some(Ok(()))
    );
    assert_eq!(
        admit_session_destination(&open, &test_context(false, true, false)),
        Some(Err(AdmissionDenied))
    );
    assert_eq!(
        admit_session_destination(&resume, &test_context(false, false, false)),
        Some(Err(AdmissionDenied))
    );
    assert_eq!(
        admit_session_destination(&resume, &test_context(true, false, false)),
        Some(Ok(()))
    );
    assert_eq!(
        admit_session_destination(&resume, &test_context(false, true, false)),
        Some(Ok(()))
    );
    assert_eq!(
        admit_session_destination(&echo, &test_context(true, false, true)),
        None
    );

    assert_eq!(
        admit_with(&echo, &test_context(true, false, true), |d| {
            d == ECHO_DESTINATION
        }),
        Ok(())
    );
    assert_eq!(
        admit_with(&echo, &test_context(true, false, false), |d| {
            d == ECHO_DESTINATION
        }),
        Err(AdmissionDenied)
    );
    assert_eq!(
        admit_with(&unknown, &test_context(true, false, true), |d| {
            d == ECHO_DESTINATION
        }),
        Err(AdmissionDenied)
    );
}

#[test]
fn bridge_builder_rejects_duplicate_and_invalid_routes() {
    let mut builder: BridgeBuilder<DemoCommand, DemoEvent> = Bridge::builder();
    assert!(matches!(
        builder.register_route("", DemoKind::Echo, |_, _| Err(Rejection::Invalid)),
        Err(DispatchBuildError::InvalidRoute(_))
    ));
    builder
        .register_route(ECHO_DESTINATION, DemoKind::Echo, |_, _| {
            Err(Rejection::Invalid)
        })
        .expect("first registration succeeds");
    assert!(matches!(
        builder.register_route(ECHO_DESTINATION, DemoKind::Echo, |_, _| Err(
            Rejection::Invalid
        )),
        Err(DispatchBuildError::DuplicateRoute(_))
    ));
}

#[test]
fn dispatch_reply_serializes_without_cookie_and_enforces_limit() {
    let reply = DispatchReply::session(
        DemoEvent::Paired {
            request_id: "req-1".into(),
        },
        "csrf-token".into(),
        Some("forge_ui=secret; HttpOnly".into()),
    );
    let response = reply.into_response(4096).expect("within limit");
    assert_eq!(response.status, 200);
    assert_eq!(
        response.cookie.as_deref(),
        Some("forge_ui=secret; HttpOnly")
    );
    let body = String::from_utf8(response.body).expect("utf-8 json");
    assert!(body.contains("\"protocol_version\":1"));
    assert!(body.contains("\"csrf\":\"csrf-token\""));
    assert!(!body.contains("forge_ui=secret"));

    let plain = DispatchReply::event(DemoEvent::Echoed {
        request_id: "req-2".into(),
        text: "hello".into(),
    });
    let plain_resp = plain.into_response(4096).expect("plain reply");
    let plain_body = String::from_utf8(plain_resp.body).expect("utf-8 json");
    assert!(!plain_body.contains("csrf"));
    assert!(plain_resp.cookie.is_none());

    let tiny = DispatchReply::event(DemoEvent::Echoed {
        request_id: "req-3".into(),
        text: "this payload is larger than ten bytes".into(),
    });
    assert_eq!(tiny.into_response(10), Err(Rejection::Limit));
}

#[test]
fn bridge_handles_end_to_end_non_ide_session_and_command_roundtrip() {
    let session = Rc::new(RefCell::new(
        Session::new(SessionConfig::default(), ()).expect("session"),
    ));
    let pairing_code = session
        .borrow()
        .pairing_code()
        .expect("pairing code")
        .to_owned();

    let mut builder: BridgeBuilder<DemoCommand, DemoEvent> = Bridge::builder();
    let pair_session = Rc::clone(&session);
    builder
        .register_route(SESSION_OPEN_DESTINATION, DemoKind::Pair, move |cmd, ctx| {
            let DemoCommand::Pair { request_id, code } = cmd else {
                return Err(Rejection::Invalid);
            };
            if request_id != ctx.request_id {
                return Err(Rejection::Invalid);
            }
            let mut s = pair_session.borrow_mut();
            if !s.pair(&code) {
                return Err(Rejection::Denied);
            }
            Ok(DispatchReply::session(
                DemoEvent::Paired { request_id },
                s.csrf().to_owned(),
                Some(s.cookie_header()),
            ))
        })
        .expect("register open");
    builder
        .register_route(ECHO_DESTINATION, DemoKind::Echo, |cmd, ctx| {
            let DemoCommand::Echo { request_id, text } = cmd else {
                return Err(Rejection::Invalid);
            };
            if request_id != ctx.request_id {
                return Err(Rejection::Invalid);
            }
            Ok(DispatchReply::event(DemoEvent::Echoed { request_id, text }))
        })
        .expect("register echo");
    let bridge = builder.build(|header, ctx| admit_with(header, ctx, |d| d == ECHO_DESTINATION));

    let config = DispatchConfig::new(TEST_ORIGIN, 4096);
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(5);

    // 1. Unauthenticated echo is denied.
    let unauth_echo = dispatch_request(
        ECHO_DESTINATION,
        "req-echo-0",
        br#"{"kind":"echo","request_id":"req-echo-0","text":"hi"}"#,
    );
    assert_eq!(
        bridge.handle_http(&unauth_echo, &config, &*session.borrow(), &stop, deadline),
        Err(Rejection::Denied)
    );

    // 2. Payload kind mismatch on open route is rejected as invalid.
    let mismatch = dispatch_request(
        SESSION_OPEN_DESTINATION,
        "req-open-bad",
        br#"{"kind":"echo","request_id":"req-open-bad","text":"hi"}"#,
    );
    assert_eq!(
        bridge.handle_http(&mismatch, &config, &*session.borrow(), &stop, deadline),
        Err(Rejection::Invalid)
    );

    // 3. Pair through the bridge via handle_http_with so RefCell borrow drops before handler runs.
    let pair_body =
        format!(r#"{{"kind":"pair","request_id":"req-open-1","code":"{pairing_code}"}}"#);
    let pair_req = dispatch_request(SESSION_OPEN_DESTINATION, "req-open-1", pair_body.as_bytes());
    let pair_resp = bridge
        .handle_http_with(&pair_req, &config, &stop, deadline, |head| {
            head.into_session_context(&*session.borrow(), deadline)
        })
        .expect("pairing succeeds");
    assert_eq!(pair_resp.status, 200);
    let cookie_pair = pair_resp
        .cookie
        .as_deref()
        .expect("set-cookie header")
        .split(';')
        .next()
        .expect("cookie key=value")
        .to_owned();
    let csrf = session.borrow().csrf().to_owned();

    // 4. Authenticated echo with matching cookie + CSRF succeeds.
    let mut auth_echo = dispatch_request(
        ECHO_DESTINATION,
        "req-echo-1",
        br#"{"kind":"echo","request_id":"req-echo-1","text":"wave1a"}"#,
    );
    auth_echo.headers.insert("cookie".into(), cookie_pair);
    auth_echo.headers.insert(DEFAULT_CSRF_HEADER.into(), csrf);
    let echo_resp = bridge
        .handle_http(&auth_echo, &config, &*session.borrow(), &stop, deadline)
        .expect("authenticated echo succeeds");
    assert_eq!(echo_resp.status, 200);
    let body = String::from_utf8(echo_resp.body).expect("utf-8 json");
    assert!(body.contains("\"text\":\"wave1a\""));

    // 5. Stopped host returns Unavailable.
    stop.store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(
        bridge.handle_http(&auth_echo, &config, &*session.borrow(), &stop, deadline),
        Err(Rejection::Unavailable)
    );
}
