use super::*;
use crate::config::OAuthConfig;
use crate::oauth::{s256, scrypt, urlencode_pairs, DualAuth, OAuthServer};
use crate::util::{sha256_hex, token_hex};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const CLIENT: &str = "hmcpc_0123456789abcdef";
const SECRET: &str = "fixture-client";
const PASSWORD: &str = "fixture-operator";
const CALLBACK: &str = "https://portal.fixture/callback/mcp";
const VERIFIER: &str = "fixturePKCEcode-verifier-with-43-char-input-000001";
const FORM: &str = "application/x-www-form-urlencoded";

struct OAuthFixture {
    app: Arc<McpApp>,
    path: PathBuf,
}

impl OAuthFixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("forge-http-oauth-{}", token_hex(16)));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        let clients = path.join("clients.json");
        write_private(
            &clients,
            json!({"version":1, "clients":[{
                "client_id":CLIENT, "name":"Fixture Reader",
                "secret_sha256":sha256_hex(SECRET.as_bytes()),
                "redirect_prefixes":["https://portal.fixture/callback/"], "scopes":["read"]
            }]}),
        );
        let operator = path.join("operator.json");
        let salt = b"fixture-password";
        // The test credential is private to this fixture. Use small costs so the
        // real verification and rate limit run within the transport deadline.
        let hash = scrypt(PASSWORD.as_bytes(), salt, 16, 1, 1, 32).unwrap();
        write_private(
            &operator,
            json!({
                "version":1, "username":"operator", "scrypt":{
                    "n":16,"r":1,"p":1,"salt":STANDARD.encode(salt),"hash":STANDARD.encode(hash)
                }
            }),
        );
        let oauth = Arc::new(
            OAuthServer::new(&OAuthConfig {
                enabled: true,
                issuer: format!("https://{HOST}"),
                clients_file: clients.to_str().unwrap().into(),
                operator_file: operator.to_str().unwrap().into(),
                state_db: path.join("state.sqlite3").to_str().unwrap().into(),
                ..Default::default()
            })
            .unwrap(),
        );
        let static_store = path.join("tokens.json");
        write_private(&static_store, json!({"version":1, "tokens":[]}));
        let (mut app, _) = application(false, 1);
        let app_mut = Arc::get_mut(&mut app).unwrap();
        app_mut.auth = Arc::new(DualAuth {
            static_auth: Arc::new(crate::auth::BearerTokenAuth::new(static_store)),
            oauth: Some(oauth.clone()),
        });
        app_mut.oauth = Some(oauth);
        app_mut.login_limiter = Arc::new(FailureLimiter::new(1, 60, 90, 120));
        Self { app, path }
    }

    fn send(&self, method: &str, route: &str, extra: &[(&str, &str)], body: &str) -> Reply {
        let mut headers = vec![("Host", HOST)];
        headers.extend_from_slice(extra);
        transact(self.app.clone(), &[request(method, route, &headers, body)]).remove(0)
    }

    fn form(&self, route: &str, params: BTreeMap<String, String>, cookie: Option<&str>) -> Reply {
        let mut headers = vec![("Content-Type", FORM), ("Origin", "https://mcp.fixture")];
        if let Some(cookie) = cookie {
            headers.push(("Cookie", cookie));
        }
        self.send("POST", route, &headers, &encode(params))
    }
}

impl Drop for OAuthFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write_private(path: &Path, doc: Value) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(doc.to_string().as_bytes()).unwrap();
}

fn encode(params: BTreeMap<String, String>) -> String {
    urlencode_pairs(&params.into_iter().collect::<Vec<_>>())
}

fn fields<const N: usize>(pairs: [(&str, &str); N]) -> BTreeMap<String, String> {
    pairs
        .into_iter()
        .map(|(key, val)| (key.into(), val.into()))
        .collect()
}

fn authorize() -> BTreeMap<String, String> {
    let challenge = s256(VERIFIER);
    fields([
        ("response_type", "code"),
        ("client_id", CLIENT),
        ("redirect_uri", CALLBACK),
        ("scope", "read"),
        ("state", "fixture state"),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ])
}

fn header<'a>(reply: &'a Reply, name: &str) -> &'a str {
    reply
        .head
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then_some(value)
        })
        .unwrap_or_else(|| panic!("missing {name} in {}", reply.head))
}

fn consent(fixture: &OAuthFixture, params: BTreeMap<String, String>) -> (String, String) {
    let reply = fixture.send(
        "GET",
        &format!("/oauth/authorize?{}", encode(params)),
        &[],
        "",
    );
    assert_eq!(reply.status, 200);
    let cookie = header(&reply, "Set-Cookie");
    assert!(cookie.contains("; Secure; HttpOnly; SameSite=Strict;"));
    assert!(header(&reply, "Content-Security-Policy").contains("frame-ancestors 'none'"));
    assert_eq!(header(&reply, "Cache-Control"), "no-store");
    let html = reply.body.as_str().unwrap();
    let csrf = html
        .split_once("name=\"csrf\" value=\"")
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0;
    (cookie.split_once(';').unwrap().0.into(), csrf.into())
}

#[test]
fn consent_rejects_changed_binding_and_throttles_incorrect_operator_password() {
    let fixture = OAuthFixture::new();
    let mut params = authorize();
    let (cookie, csrf) = consent(&fixture, params.clone());
    params.insert("csrf".into(), csrf);
    params.insert("decision".into(), "allow".into());
    let mut changed = params.clone();
    changed.insert("state".into(), "different".into());
    let reply = fixture.form("/oauth/authorize", changed, Some(&cookie));
    assert_eq!(reply.status, 403);
    assert!(reply.body.as_str().unwrap().contains("session expired"));
    params.insert("password".into(), "wrong-fixture-password".into());
    let failed = fixture.form("/oauth/authorize", params.clone(), Some(&cookie));
    assert_eq!(failed.status, 401);
    assert!(failed
        .body
        .as_str()
        .unwrap()
        .contains("Incorrect password."));
    let locked = fixture.form("/oauth/authorize", params.clone(), Some(&cookie));
    assert_eq!(locked.status, 429);
    assert!(header(&locked, "Retry-After").parse::<u64>().unwrap() > 0);
    params.insert("decision".into(), "deny".into());
    let denied = fixture.form("/oauth/authorize", params, Some(&cookie));
    assert_eq!(denied.status, 302);
    assert!(header(&denied, "Location").starts_with(&format!("{CALLBACK}?error=access_denied")));
    assert!(header(&denied, "Set-Cookie").contains("Max-Age=0"));
}

#[test]
fn approved_consent_issues_bearer_and_revocation_is_observable_over_http() {
    let fixture = OAuthFixture::new();
    let metadata = fixture.send("GET", "/.well-known/oauth-protected-resource", &[], "");
    assert_eq!(metadata.status, 200);
    assert_eq!(metadata.body["resource"], format!("https://{HOST}/mcp"));

    let code = issue_code(&fixture);
    let invalid = fixture.send(
        "POST",
        "/oauth/token",
        &[("Content-Type", "application/json")],
        "{}",
    );
    assert_eq!(invalid.status, 400);
    assert_eq!(invalid.body["error"], "invalid_request");
    let duplicate = fixture.send(
        "POST",
        "/oauth/token",
        &[("Content-Type", FORM)],
        "client_id=one&client_id=two",
    );
    assert_eq!(duplicate.body["error"], "invalid_request");
    let token = fixture.form(
        "/oauth/token",
        fields([
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT),
            ("client_secret", SECRET),
            ("code", &code),
            ("redirect_uri", CALLBACK),
            ("code_verifier", VERIFIER),
        ]),
        None,
    );
    assert_eq!(token.status, 200, "{}", token.body);
    assert_eq!(header(&token, "Pragma"), "no-cache");
    let access = token.body["access_token"].as_str().unwrap();
    let auth = format!("Bearer {access}");
    let request = r#"{"jsonrpc":"2.0","method":"ping","id":1}"#;
    let json_headers = [
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
    ];
    let ok = fixture.send("POST", MCP_PATH, &json_headers, request);
    assert_eq!(ok.status, 200);
    assert_eq!(ok.body["result"], json!({}));
    let revoked = fixture.form(
        "/oauth/revoke",
        fields([
            ("client_id", CLIENT),
            ("client_secret", SECRET),
            ("token", access),
        ]),
        None,
    );
    assert_eq!(revoked.status, 200);
    let unauthorized = fixture.send("POST", MCP_PATH, &json_headers, request);
    assert_eq!(unauthorized.status, 401);
    assert!(header(&unauthorized, "WWW-Authenticate").contains("resource_metadata="));
}

fn issue_code(fixture: &OAuthFixture) -> String {
    let mut params = authorize();
    let (cookie, csrf) = consent(fixture, params.clone());
    params.insert("csrf".into(), csrf);
    params.insert("decision".into(), "allow".into());
    params.insert("password".into(), PASSWORD.into());
    let approved = fixture.form("/oauth/authorize", params, Some(&cookie));
    assert_eq!(approved.status, 302);
    let (code, state) = header(&approved, "Location")
        .strip_prefix(&format!("{CALLBACK}?code="))
        .unwrap()
        .split_once("&state=")
        .unwrap();
    assert_eq!(state, "fixture+state");
    assert!(header(&approved, "Set-Cookie").contains("Max-Age=0"));

    code.to_string()
}

#[path = "presence_auth_scene.rs"]
mod presence_auth_scene;
