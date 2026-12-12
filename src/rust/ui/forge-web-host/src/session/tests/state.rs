use crate::http::{Rejection, Request};
use crate::session::{
    constant_time_token_eq, https_authority, random_token, validate_csp, ResumeOutcome, Session,
    SessionAuth, SessionConfig, SessionError, DEFAULT_COOKIE_NAME, DEFAULT_COOKIE_PATH,
    DEFAULT_CSP, DEFAULT_CSRF_HEADER, MAX_PAIRING_TTL, MAX_SESSION_TTL, TOKEN_HEX_LEN,
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

fn extract_cookie_value(header: &str, name: &str) -> String {
    let prefix = format!("{name}=");
    header
        .split(';')
        .next()
        .and_then(|part| part.strip_prefix(&prefix))
        .expect("cookie header should start with `<name>=<value>`")
        .to_owned()
}

#[test]
fn random_token_produces_distinct_256_bit_lowercase_hex_tokens() {
    let a = random_token().unwrap();
    let b = random_token().unwrap();
    assert_eq!(a.len(), TOKEN_HEX_LEN);
    assert_eq!(b.len(), TOKEN_HEX_LEN);
    assert!(a
        .bytes()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_ne!(a, b);
    assert!(constant_time_token_eq(&a, &a));
    assert!(!constant_time_token_eq(&a, &b));
    assert!(!constant_time_token_eq("short", "short"));
}

#[test]
fn session_auth_serde_preserves_snake_case_wire_values() {
    assert_eq!(SessionAuth::default(), SessionAuth::Pairing);
    assert_eq!(
        serde_json::from_str::<SessionAuth>("\"pairing\"").unwrap(),
        SessionAuth::Pairing
    );
    assert_eq!(
        serde_json::from_str::<SessionAuth>("\"trusted_proxy\"").unwrap(),
        SessionAuth::TrustedProxy
    );
    assert!(serde_json::from_str::<SessionAuth>("\"Pairing\"").is_err());
}

#[test]
fn session_config_validation_rejects_bad_limits_cookie_and_csp() {
    assert!(SessionConfig::default().validate().is_ok());

    let mut cfg = SessionConfig::default();
    cfg.pairing_ttl = Duration::ZERO;
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration("invalid limits"))
    );

    let mut cfg = SessionConfig::default();
    cfg.pairing_ttl = MAX_PAIRING_TTL + Duration::from_secs(1);
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration("invalid limits"))
    );

    let mut cfg = SessionConfig::default();
    cfg.session_ttl = Duration::ZERO;
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration("invalid limits"))
    );

    let mut cfg = SessionConfig::default();
    cfg.session_ttl = MAX_SESSION_TTL + Duration::from_secs(1);
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration("invalid limits"))
    );

    let cfg = SessionConfig::default().with_max_pairing_attempts(0);
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration("invalid limits"))
    );

    let cfg = SessionConfig::default().with_cookie_name("bad;name");
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration("invalid session cookie name"))
    );

    let cfg = SessionConfig::default().with_cookie_path("relative/path");
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration("invalid session cookie path"))
    );

    let cfg = SessionConfig::default().with_csp("default-src 'none'\r\nX-Injected: 1");
    assert_eq!(
        cfg.validate(),
        Err(SessionError::Configuration(
            "invalid content-security-policy"
        ))
    );
    assert!(validate_csp("").is_err());
    assert!(validate_csp(DEFAULT_CSP).is_ok());
}

#[test]
fn https_authority_validates_canonical_origins_only() {
    assert_eq!(
        https_authority("https://forge.example.com").unwrap(),
        "forge.example.com"
    );
    assert_eq!(
        https_authority("https://forge.example.com:8443").unwrap(),
        "forge.example.com:8443"
    );
    for invalid in [
        "http://forge.example.com",
        "https://forge.example.com:443",
        "https://forge.example.com:0",
        "https://forge.example.com:08443",
        "https://Forge.example.com",
        "https://forge.example.com/",
        "https://127.0.0.1",
        "https://a.0x7f",
        "https://forge.example.com.",
        "https://-bad.example.com",
    ] {
        assert_eq!(
            https_authority(invalid),
            Err(SessionError::Configuration(
                "canonical HTTPS public origin required"
            )),
            "expected rejection for {invalid}"
        );
    }
}

#[test]
fn pairing_session_enforces_one_use_code_attempt_limit_expiry_and_csrf() {
    let start = Instant::now();
    let cfg = SessionConfig::new(
        SessionAuth::Pairing,
        Duration::from_secs(60),
        Duration::from_secs(120),
        false,
    );
    let mut session = Session::new_at(cfg, 42u32, start).unwrap();
    let code = session.pairing_code().expect("pairing code").to_owned();
    let cookie = extract_cookie_value(&session.cookie_header(), DEFAULT_COOKIE_NAME);
    let csrf = session.csrf().to_owned();

    assert_eq!(session.auth_mode(), SessionAuth::Pairing);
    assert_eq!(*session.body(), 42);
    assert_eq!(session.csp(), DEFAULT_CSP);
    assert_eq!(session.cookie_name(), DEFAULT_COOKIE_NAME);
    assert_eq!(session.cookie_path(), DEFAULT_COOKIE_PATH);
    assert!(!session.cookie_header().contains("; Secure"));
    assert!(!session.authenticated_at(Some(&cookie), start));
    assert!(!session.authorized_at(Some(&cookie), Some(&csrf), start));

    // Wrong code fails; valid code succeeds once and consumes pairing secret.
    assert!(!session.pair_at(&"0".repeat(TOKEN_HEX_LEN), start));
    assert!(session.pair_at(&code, start));
    assert!(session.pairing_code().is_none());
    assert!(!session.pair_at(&code, start));

    assert!(session.authenticated_at(Some(&cookie), start));
    assert!(session.csrf_matches(Some(&csrf)));
    assert!(session.authorized_at(Some(&cookie), Some(&csrf), start));
    assert!(!session.authorized_at(Some(&cookie), Some(&"f".repeat(TOKEN_HEX_LEN)), start));

    // Expired session rejects cookie and authorization.
    let expired = start + Duration::from_secs(120);
    assert!(!session.authenticated_at(Some(&cookie), expired));
    assert!(!session.authorized_at(Some(&cookie), Some(&csrf), expired));
}

#[test]
fn pairing_session_locks_out_after_max_attempts_or_pairing_expiry() {
    let start = Instant::now();
    let cfg = SessionConfig::new(
        SessionAuth::Pairing,
        Duration::from_secs(10),
        Duration::from_secs(60),
        true,
    )
    .with_max_pairing_attempts(2);
    let mut session = Session::new_at(cfg.clone(), (), start).unwrap();
    let code = session.pairing_code().unwrap().to_owned();
    assert!(session.cookie_header().contains("; Secure"));
    assert!(!session.pair_at("wrong", start));
    assert!(!session.pair_at("wrong", start));
    // Third attempt fails even with the real pairing code.
    assert!(!session.pair_at(&code, start));

    // Pairing TTL expiry also rejects even on first attempt.
    let mut expiring = Session::new_at(cfg, (), start).unwrap();
    let code = expiring.pairing_code().unwrap().to_owned();
    assert!(!expiring.pair_at(&code, start + Duration::from_secs(10)));
}

#[test]
fn trusted_proxy_resume_opens_reuses_active_and_rotates_on_expiry() {
    #[derive(Debug, Default, PartialEq, Eq)]
    struct AppBody {
        epoch_copy: String,
        counter: u32,
    }

    let start = Instant::now();
    let cfg = SessionConfig::new(
        SessionAuth::TrustedProxy,
        Duration::from_secs(60),
        Duration::from_secs(30),
        true,
    );
    let mut session = Session::try_new_at(cfg, start, |epoch| {
        Ok::<AppBody, SessionError>(AppBody {
            epoch_copy: epoch.to_owned(),
            counter: 7,
        })
    })
    .unwrap();

    assert!(session.pairing_code().is_none());
    assert!(!session.pair_at(&"a".repeat(TOKEN_HEX_LEN), start));

    let initial_epoch = session.epoch().to_owned();
    let initial_csrf = session.csrf().to_owned();
    let initial_cookie = extract_cookie_value(&session.cookie_header(), DEFAULT_COOKIE_NAME);
    assert_eq!(session.body().epoch_copy, initial_epoch);

    // First resume opens the session without rotating credentials or body.
    let mut rotated_cb = false;
    assert_eq!(
        session
            .resume_proxy_at_with(start, |_, _| rotated_cb = true)
            .unwrap(),
        ResumeOutcome::Opened
    );
    assert!(!rotated_cb);
    assert_eq!(session.epoch(), initial_epoch);
    assert_eq!(session.csrf(), initial_csrf);
    assert_eq!(session.body().counter, 7);
    assert!(session.authorized_at(Some(&initial_cookie), Some(&initial_csrf), start));

    // Resuming while active keeps the exact same session and credentials.
    let mid = start + Duration::from_secs(15);
    assert_eq!(
        session
            .resume_proxy_at_with(mid, |_, _| rotated_cb = true)
            .unwrap(),
        ResumeOutcome::Active
    );
    assert!(!rotated_cb);
    assert_eq!(session.epoch(), initial_epoch);

    // After TTL expiry, resume rotates cookie, CSRF, epoch, and invokes on_rotate.
    let after = start + Duration::from_secs(30);
    assert_eq!(
        session
            .resume_proxy_at_with(after, |body, new_epoch| {
                rotated_cb = true;
                body.epoch_copy = new_epoch.to_owned();
                body.counter = 0;
            })
            .unwrap(),
        ResumeOutcome::Rotated
    );
    assert!(rotated_cb);
    assert_ne!(session.epoch(), initial_epoch);
    assert_ne!(session.csrf(), initial_csrf);
    let rotated_cookie = extract_cookie_value(&session.cookie_header(), DEFAULT_COOKIE_NAME);
    assert_ne!(rotated_cookie, initial_cookie);
    assert_eq!(session.body().epoch_copy, session.epoch());
    assert_eq!(session.body().counter, 0);
    assert!(!session.authenticated_at(Some(&initial_cookie), after));
    assert!(session.authorized_at(Some(&rotated_cookie), Some(session.csrf()), after));

    // Default-body convenience `resume_proxy_at` resets body on subsequent rotation.
    session.body_mut().counter = 99;
    let later = after + Duration::from_secs(30);
    assert_eq!(
        session.resume_proxy_at(later).unwrap(),
        ResumeOutcome::Rotated
    );
    assert_eq!(*session.body(), AppBody::default());
}

#[test]
fn request_authorized_checks_custom_cookie_and_csrf_header() {
    let start = Instant::now();
    let cfg = SessionConfig::new(
        SessionAuth::TrustedProxy,
        Duration::from_secs(60),
        Duration::from_secs(60),
        true,
    )
    .with_cookie_name("custom_ui")
    .with_cookie_path("/custom/dispatch");
    let mut session = Session::new_at(cfg, (), start).unwrap();
    session.resume_proxy_at(start).unwrap();
    let cookie_header = session.cookie_header();
    assert!(cookie_header.contains("Path=/custom/dispatch"));
    let cookie = extract_cookie_value(&cookie_header, "custom_ui");
    let csrf = session.csrf().to_owned();

    let mut headers = BTreeMap::new();
    headers.insert("cookie".into(), format!("other=1; custom_ui={cookie}"));
    headers.insert(DEFAULT_CSRF_HEADER.into(), csrf);
    let req = Request {
        method: "POST".into(),
        path: "/custom/dispatch".into(),
        headers,
        body: Vec::new(),
    };
    assert_eq!(session.request_authorized_at(&req, start), Ok(true));

    // Duplicate session cookie is rejected as invalid.
    let mut dup_headers = BTreeMap::new();
    dup_headers.insert(
        "cookie".into(),
        format!("custom_ui={cookie}; custom_ui={cookie}"),
    );
    let dup_req = Request {
        method: "POST".into(),
        path: "/custom/dispatch".into(),
        headers: dup_headers,
        body: Vec::new(),
    };
    assert_eq!(
        session.request_authorized_at(&dup_req, start),
        Err(Rejection::Invalid)
    );
}
