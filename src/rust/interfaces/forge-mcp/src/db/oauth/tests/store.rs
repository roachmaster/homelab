use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::db::oauth::{s256, OAuthError, OAuthServer, OAuthStore, StoreError};
use crate::db::util::{sha256_hex, token_hex};

const CLIENT: &str = "hmcpc_0123456789abcdef";
const OTHER: &str = "hmcpc_fedcba9876543210";
const REDIRECT: &str = "https://portal.fixture/callback/mcp?mode=read";
const SECRET: &str = "fixture-only/oauth+client";
const VERIFIER: &str = "fixturePKCEcode-verifier-with-43-char-input-000001";

struct PrivateFixture(PathBuf);

impl PrivateFixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("forge-oauth-tests-{}", token_hex(16)));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
    fn store(&self) -> (OAuthStore, Arc<AtomicU64>) {
        let mut store = OAuthStore::new(self.0.join("oauth.sqlite3").to_str().unwrap()).unwrap();
        let clock = Arc::new(AtomicU64::new(10_000));
        let time = clock.clone();
        store.clock = Box::new(move || time.load(Ordering::SeqCst) as f64);
        (store, clock)
    }
    fn server(&self) -> OAuthServer {
        let clients = self.0.join("clients.json");
        write_private(
            &clients,
            &json!({
                "version":1, "clients":[{
                    "client_id":CLIENT, "name":"Fixture <Reader>",
                    "secret_sha256":sha256_hex(SECRET.as_bytes()),
                    "redirect_prefixes":["https://portal.fixture/callback/"],
                    "scopes":["read"]
                }]
            }),
        );
        OAuthServer::new(&crate::db::config::OAuthConfig {
            enabled: true,
            issuer: "https://mcp.fixture/".into(),
            clients_file: clients.to_str().unwrap().into(),
            operator_file: self.0.join("operator.json").to_str().unwrap().into(),
            state_db: self.0.join("oauth.sqlite3").to_str().unwrap().into(),
            access_ttl_seconds: 90,
            ..Default::default()
        })
        .unwrap()
    }
}

impl Drop for PrivateFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_private(path: &Path, value: &Value) {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(value.to_string().as_bytes()).unwrap();
}

fn oauth_error<T>(result: Result<T, StoreError>, expected: &str, detail: &str) -> OAuthError {
    let Err(StoreError::OAuth(error)) = result else {
        panic!("expected OAuth error {expected}");
    };
    assert_eq!(error.error, expected);
    assert!(error.description.contains(detail), "{}", error.description);
    error
}

fn issue(store: &OAuthStore, client: &str) -> (String, String, String, String) {
    let code = store
        .create_code(client, REDIRECT, &s256(VERIFIER), "read", 30)
        .unwrap();
    let (access, refresh, scope) = store
        .exchange_code(client, Some(&code), Some(REDIRECT), Some(VERIFIER), 90, 300)
        .unwrap();
    assert_eq!(scope, "read");
    let (grant, owner, scope) = store.lookup_access(&access).unwrap();
    assert_eq!((owner.as_str(), scope.as_str()), (client, "read"));
    (code, access, refresh, grant)
}

#[test]
fn authorization_code_is_bound_consumed_and_replay_revokes_the_grant() {
    let fixture = PrivateFixture::new();
    let (store, _) = fixture.store();
    let (code, access, refresh, grant) = issue(&store, CLIENT);
    assert_ne!(code, access);
    assert_eq!(store.list_grants().unwrap()[0].live_refresh_tokens, 1);
    oauth_error(
        store.exchange_code(CLIENT, Some(&code), Some(REDIRECT), Some(VERIFIER), 90, 300),
        "invalid_grant",
        "already used",
    );
    assert!(store.lookup_access(&access).is_none());
    oauth_error(
        store.refresh(CLIENT, Some(&refresh), None, 90, 300),
        "invalid_grant",
        "revoked",
    );
    let rows = store.list_grants().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].grant_id, grant);
    assert_eq!(
        rows[0].revoke_reason.as_deref(),
        Some("authorization code reused")
    );
    assert_eq!(rows[0].live_refresh_tokens, 0);
}

#[test]
fn unsuccessful_code_exchange_commits_consumption_without_issuing_tokens() {
    let fixture = PrivateFixture::new();
    let (store, clock) = fixture.store();
    for (client, uri, verifier, seconds, detail) in [
        (OTHER, REDIRECT, VERIFIER, 0, "another client"),
        (
            CLIENT,
            "https://portal.fixture/callback/different",
            VERIFIER,
            0,
            "redirect_uri",
        ),
        (
            CLIENT,
            REDIRECT,
            "different-verifier-with-a-valid-format-01234567890",
            0,
            "PKCE",
        ),
        (CLIENT, REDIRECT, VERIFIER, 30, "expired"),
    ] {
        let code = store
            .create_code(CLIENT, REDIRECT, &s256(VERIFIER), "read", 30)
            .unwrap();
        clock.fetch_add(seconds, Ordering::SeqCst);
        oauth_error(
            store.exchange_code(client, Some(&code), Some(uri), Some(verifier), 90, 300),
            "invalid_grant",
            detail,
        );
        oauth_error(
            store.exchange_code(CLIENT, Some(&code), Some(REDIRECT), Some(VERIFIER), 90, 300),
            "invalid_grant",
            "already used",
        );
    }
    assert!(store.list_grants().unwrap().is_empty());
}

#[test]
fn refresh_authority_and_expiry_are_fenced_and_reuse_revokes_all_access() {
    let fixture = PrivateFixture::new();
    let (store, clock) = fixture.store();
    let (_, access, refresh, grant) = issue(&store, CLIENT);
    oauth_error(
        store.refresh(OTHER, Some(&refresh), None, 90, 300),
        "invalid_grant",
        "another client",
    );
    oauth_error(
        store.refresh(CLIENT, Some(&refresh), Some("read write"), 90, 300),
        "invalid_scope",
        "exceeds",
    );
    clock.fetch_add(90, Ordering::SeqCst);
    assert!(store.lookup_access(&access).is_none());
    let (next_access, next_refresh, scope) = store
        .refresh(CLIENT, Some(&refresh), Some("read"), 90, 300)
        .unwrap();
    assert_eq!(scope, "read");
    assert_ne!(next_refresh, refresh);
    assert_eq!(store.lookup_access(&next_access).unwrap().0, grant);
    assert_eq!(store.list_grants().unwrap()[0].live_refresh_tokens, 1);
    oauth_error(
        store.refresh(CLIENT, Some(&refresh), None, 90, 300),
        "invalid_grant",
        "grant revoked",
    );
    assert!(store.lookup_access(&next_access).is_none());
    assert_eq!(
        store.list_grants().unwrap()[0].revoke_reason.as_deref(),
        Some("refresh token reused")
    );
    let (_, _, expiring, _) = issue(&store, CLIENT);
    clock.fetch_add(300, Ordering::SeqCst);
    oauth_error(
        store.refresh(CLIENT, Some(&expiring), None, 90, 300),
        "invalid_grant",
        "expired",
    );
}

#[test]
fn client_and_operator_revocation_have_distinct_token_and_grant_scopes() {
    let fixture = PrivateFixture::new();
    let (store, _) = fixture.store();
    let (_, access, refresh, first) = issue(&store, CLIENT);
    let (_, other_access, _, other) = issue(&store, OTHER);
    assert!(!store.revoke_token(OTHER, Some(&refresh)).unwrap());
    assert!(store.lookup_access(&access).is_some());
    assert!(store.revoke_token(CLIENT, Some(&access)).unwrap());
    assert!(store.lookup_access(&access).is_none());
    let (rotated, renewed, _) = store
        .refresh(CLIENT, Some(&refresh), None, 90, 300)
        .unwrap();
    assert!(store.revoke_token(CLIENT, Some(&renewed)).unwrap());
    assert!(store.lookup_access(&rotated).is_none());
    assert_eq!(store.revoke_grants(None, Some("missing")).unwrap(), 0);
    assert_eq!(store.revoke_grants(Some(&other), None).unwrap(), 1);
    assert!(store.lookup_access(&other_access).is_none());
    let (_, access_a, _, _) = issue(&store, CLIENT);
    let (_, access_b, _, _) = issue(&store, OTHER);
    assert_eq!(store.revoke_grants(None, Some(CLIENT)).unwrap(), 2);
    assert!(store.lookup_access(&access_a).is_none());
    assert!(store.lookup_access(&access_b).is_some());
    assert!(store
        .list_grants()
        .unwrap()
        .iter()
        .any(|row| row.grant_id == first
            && row.revoke_reason.as_deref() == Some("revoked by client")));
}

fn fields<const N: usize>(pairs: [(&str, &str); N]) -> BTreeMap<String, String> {
    pairs
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn authorize() -> BTreeMap<String, String> {
    fields([
        ("client_id", CLIENT),
        ("redirect_uri", REDIRECT),
        ("response_type", "code"),
        ("code_challenge_method", "S256"),
        ("code_challenge", &s256(VERIFIER)),
        ("scope", "read read"),
        ("state", "carry & preserve"),
    ])
}

#[test]
fn registered_redirects_are_checked_before_returning_protocol_errors() {
    let fixture = PrivateFixture::new();
    let server = fixture.server();
    let mut invalid = authorize();
    invalid.insert(
        "redirect_uri".into(),
        "https://another.fixture/callback/mcp".into(),
    );
    assert!(server
        .validate_authorize(&invalid)
        .err()
        .unwrap()
        .contains("not registered"));
    for (key, value, code) in [
        ("response_type", "token", "unsupported_response_type"),
        ("code_challenge_method", "plain", "invalid_request"),
        ("code_challenge", "short", "invalid_request"),
        ("scope", "read write", "invalid_scope"),
        ("resource", "https://unknown.fixture", "invalid_target"),
    ] {
        let mut params = authorize();
        params.insert(key.into(), value.into());
        let (request, error) = server.validate_authorize(&params).unwrap();
        let location = server.error_redirect(&request, &error.unwrap());
        assert!(location.starts_with(&format!("{REDIRECT}&error={code}&")));
        assert!(location.contains("state=carry+%26+preserve"));
    }
    let params = authorize();
    let (request, error) = server.validate_authorize(&params).unwrap();
    assert!(error.is_none());
    assert_eq!(request.scope, "read");
    let csrf = server.csrf_value("fixture-cookie", &params);
    let mut changed = params.clone();
    changed.insert("state".into(), "different".into());
    assert_ne!(server.csrf_value("fixture-cookie", &changed), csrf);
    assert_ne!(server.csrf_value("different-cookie", &params), csrf);
    let page = server.consent_page(&request, &params, &csrf, "<Try again>");
    assert!(page.contains("Fixture &lt;Reader&gt;"));
    assert!(page.contains("&lt;Try again&gt;"));
    assert!(page.contains(&csrf));
    assert!(server
        .form_action_sources()
        .contains("https://portal.fixture"));
}

#[test]
fn confidential_client_can_exchange_and_revoke_through_real_server_handlers() {
    use base64::Engine;
    let fixture = PrivateFixture::new();
    let server = fixture.server();
    let (request, error) = server.validate_authorize(&authorize()).unwrap();
    assert!(error.is_none());
    let location = server.code_redirect(&request).unwrap();
    let (code, state) = location
        .strip_prefix(&format!("{REDIRECT}&code="))
        .unwrap()
        .split_once("&state=")
        .unwrap();
    assert_eq!(state, "carry+%26+preserve");
    let form = fields([
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", REDIRECT),
        ("code_verifier", VERIFIER),
    ]);
    let encoded = base64::engine::general_purpose::STANDARD
        .encode(format!("{CLIENT}:fixture-only%2Foauth%2Bclient"));
    let header = [("Authorization".into(), format!("Basic {encoded}"))];
    let mut conflicting = form.clone();
    conflicting.insert("client_secret".into(), SECRET.into());
    oauth_error(
        server.token(&header, &conflicting),
        "invalid_request",
        "exactly one",
    );
    let mut different = form.clone();
    different.insert("client_id".into(), OTHER.into());
    oauth_error(
        server.token(&header, &different),
        "invalid_request",
        "does not match",
    );
    let tokens = server.token(&header, &form).unwrap();
    assert_eq!(tokens["expires_in"], 90);
    let access = tokens["access_token"].as_str().unwrap();
    let principal = server.authenticate_bearer(access).unwrap();
    assert_eq!(
        principal.subject.as_deref(),
        Some("oauth:hmcpc_0123456789abcdef")
    );
    assert!(principal.has_scope("read"));
    assert!(server
        .authenticate_bearer(tokens["refresh_token"].as_str().unwrap())
        .is_none());
    let refresh = fields([
        ("client_id", CLIENT),
        ("client_secret", SECRET),
        ("grant_type", "refresh_token"),
        ("refresh_token", tokens["refresh_token"].as_str().unwrap()),
    ]);
    let rotated = server.token(&[], &refresh).unwrap();
    let revoke = fields([
        ("client_id", CLIENT),
        ("client_secret", SECRET),
        ("token", rotated["refresh_token"].as_str().unwrap()),
    ]);
    server.revoke(&[], &revoke).unwrap();
    assert!(server.authenticate_bearer(access).is_none());
    assert!(server
        .authenticate_bearer(rotated["access_token"].as_str().unwrap())
        .is_none());
}

#[test]
fn non_ascii_authorization_header_returns_a_protocol_error() {
    let fixture = PrivateFixture::new();
    let server = fixture.server();
    let header = [("Authorization".into(), "Caféélan".into())];
    let error = oauth_error(
        server.token(&header, &fields([("grant_type", "authorization_code")])),
        "invalid_client",
        "client authentication failed",
    );
    assert_eq!(error.status, 401);
}
