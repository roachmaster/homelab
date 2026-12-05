//! Private OAuth credentials, consent and code exchange for HTTP component tests.
use super::mcp as api;
use super::{request, transact, FailureLimiter, McpApp, Reply, HOST};
use api::config::OAuthConfig;
use api::oauth::{s256, scrypt, urlencode_pairs, DualAuth, OAuthServer};
use api::util::{sha256_hex, token_hex};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, io::Write, sync::Arc};

pub(super) const CLIENT: &str = "hmcpc_0123456789abcdef";
pub(super) const SECRET: &str = "fixture-client";
pub(super) const PASSWORD: &str = "fixture-operator";
pub(super) const CALLBACK: &str = "https://portal.fixture/callback/mcp";
pub(super) const VERIFIER: &str = "fixturePKCEcode-verifier-with-43-char-input-000001";
pub(super) const FORM: &str = "application/x-www-form-urlencoded";

pub(super) struct OAuthFixture {
    pub(super) app: Arc<McpApp>,
    pub(super) path: PathBuf,
}

impl OAuthFixture {
    pub(super) fn new(empty_app: impl FnOnce(&Path) -> Arc<McpApp>) -> Self {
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
        let mut app = empty_app(&path);
        let app_mut = Arc::get_mut(&mut app).unwrap();
        app_mut.auth = Arc::new(DualAuth {
            static_auth: Arc::new(api::auth::BearerTokenAuth::new(static_store)),
            oauth: Some(oauth.clone()),
        });
        app_mut.oauth = Some(oauth);
        app_mut.login_limiter = Arc::new(FailureLimiter::new(1, 60, 90, 120));
        Self { app, path }
    }

    pub(super) fn send(
        &self,
        method: &str,
        route: &str,
        extra: &[(&str, &str)],
        body: &str,
    ) -> Reply {
        let mut headers = vec![("Host", HOST)];
        headers.extend_from_slice(extra);
        transact(self.app.clone(), &[request(method, route, &headers, body)]).remove(0)
    }

    pub(super) fn form(
        &self,
        route: &str,
        params: BTreeMap<String, String>,
        cookie: Option<&str>,
    ) -> Reply {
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

pub(super) fn write_private(path: &Path, doc: Value) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(doc.to_string().as_bytes()).unwrap();
}

pub(super) fn encode(params: BTreeMap<String, String>) -> String {
    urlencode_pairs(&params.into_iter().collect::<Vec<_>>())
}

pub(super) fn fields<const N: usize>(pairs: [(&str, &str); N]) -> BTreeMap<String, String> {
    pairs
        .into_iter()
        .map(|(key, val)| (key.into(), val.into()))
        .collect()
}

pub(super) fn authorize() -> BTreeMap<String, String> {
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

pub(super) fn header<'a>(reply: &'a Reply, name: &str) -> &'a str {
    reply
        .head
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then_some(value)
        })
        .unwrap_or_else(|| panic!("missing {name} in {}", reply.head))
}

pub(super) fn consent(
    fixture: &OAuthFixture,
    params: BTreeMap<String, String>,
) -> (String, String) {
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

pub(super) fn issue_code(fixture: &OAuthFixture) -> String {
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
