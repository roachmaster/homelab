//! Minimal OAuth 2.1 authorization server (mcp_oauth.py):
//! Authorization Code + PKCE (S256 only) with pre-registered
//! confidential clients, rotating refresh tokens with reuse
//! detection, RFC 7009 revocation and a single-operator password
//! login. Secrets at rest are hashed: client secrets, codes and
//! tokens with SHA-256; the operator password with scrypt
//! (hand-rolled: PBKDF2-HMAC-SHA256 + ROMix/Salsa20/8).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::db::auth::{header_get, Principal};
use crate::db::util::{constant_time_eq, hmac_sha256, sha256_hex};

use super::crypto_files::{split_url, ReloadingFile};
use super::*;

// --- The authorization server --------------------------------------

pub struct AuthorizeRequest {
    pub client: Value,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub challenge: String,
    pub scope: String,
}

pub struct OAuthServer {
    pub config: crate::db::config::OAuthConfig,
    pub issuer: String,
    pub resource: String,
    clients: ReloadingFile,
    operator: ReloadingFile,
    pub store: OAuthStore,
    csrf_key: [u8; 32],
    refresh_ttl: i64,
}

fn form_encode(value: &str) -> String {
    // urllib.parse.quote_plus with the default safe set.
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn urlencode_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", form_encode(key), form_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// urllib.parse.unquote_plus
pub fn unquote_plus(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &bytes[index + 1..index + 3];
            if let Ok(pair) = std::str::from_utf8(hex) {
                if let Ok(value) = u8::from_str_radix(pair, 16) {
                    out.push(value);
                    index += 3;
                    continue;
                }
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

impl OAuthServer {
    pub fn new(config: &crate::db::config::OAuthConfig) -> Result<Self, String> {
        let issuer = config.issuer.trim_end_matches('/').to_string();
        let store = OAuthStore::new(&config.state_db)?;
        Ok(OAuthServer {
            config: config.clone(),
            resource: format!("{issuer}/mcp"),
            issuer,
            clients: ReloadingFile::new(
                &config.clients_file,
                "oauth clients file",
                validate_clients,
            ),
            operator: ReloadingFile::new(
                &config.operator_file,
                "oauth operator file",
                validate_operator,
            ),
            store,
            csrf_key: crate::db::util::random_bytes(32)
                .try_into()
                .expect("32 bytes"),
            refresh_ttl: config.refresh_ttl_days * 86_400,
        })
    }

    pub fn resource_metadata_url(&self) -> String {
        format!("{}/.well-known/oauth-protected-resource", self.issuer)
    }

    pub fn protected_resource_metadata(&self) -> Value {
        serde_json::json!({
            "resource": self.resource,
            "authorization_servers": [self.issuer],
            "scopes_supported": ["read"],
            "bearer_methods_supported": ["header"],
            "resource_name": "Homelab PostgreSQL (read-only)",
        })
    }

    pub fn authorization_server_metadata(&self) -> Value {
        serde_json::json!({
            "issuer": self.issuer,
            "authorization_endpoint": format!("{}/oauth/authorize", self.issuer),
            "token_endpoint": format!("{}/oauth/token", self.issuer),
            "revocation_endpoint": format!("{}/oauth/revoke", self.issuer),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"],
            "revocation_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"],
            "code_challenge_methods_supported": ["S256"],
            "scopes_supported": ["read"],
        })
    }

    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if let (_, Some(error)) = self.clients.get() {
            problems.push(format!("OAuth disabled: {error}"));
        }
        if let (_, Some(error)) = self.operator.get() {
            problems.push(format!("OAuth operator unavailable: {error}"));
        }
        problems
    }

    pub fn find_client(&self, client_id: &str) -> Option<Value> {
        let (data, _) = self.clients.get();
        data?
            .get("clients")?
            .as_array()?
            .iter()
            .find(|client| {
                client.get("client_id").and_then(Value::as_str) == Some(client_id)
                    && client.get("revoked_at").is_none_or(|value| value.is_null())
            })
            .cloned()
    }

    fn authenticate_client(
        &self,
        headers: &[(String, String)],
        form: &BTreeMap<String, String>,
    ) -> Result<Value, OAuthError> {
        let authorization = header_get(headers, "Authorization")
            .unwrap_or_default()
            .to_string();
        let (client_id, secret, used_basic) = if authorization
            .get(..6)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("basic "))
        {
            if form.contains_key("client_secret") {
                return Err(OAuthError::new(
                    "invalid_request",
                    "use exactly one client authentication method",
                ));
            }
            let malformed = || {
                let mut error =
                    OAuthError::with_status("invalid_client", "malformed Basic credentials", 401);
                error.basic = true;
                error
            };
            use base64::Engine;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(authorization[6..].trim())
                .map_err(|_| malformed())?;
            let text = String::from_utf8(decoded).map_err(|_| malformed())?;
            let (id, password) = text.split_once(':').ok_or_else(malformed)?;
            let client_id = Some(unquote_plus(id));
            let secret = Some(unquote_plus(password));
            if let Some(form_id) = form.get("client_id") {
                if Some(form_id) != client_id.as_ref() {
                    return Err(OAuthError::new(
                        "invalid_request",
                        "client_id does not match Basic credentials",
                    ));
                }
            }
            (client_id, secret, true)
        } else {
            (
                form.get("client_id").cloned(),
                form.get("client_secret").cloned(),
                false,
            )
        };
        let client = client_id.as_deref().and_then(|id| self.find_client(id));
        let expected = client
            .as_ref()
            .and_then(|client| {
                client
                    .get("secret_sha256")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "0".repeat(64));
        let valid = secret.as_deref().is_some_and(|secret| {
            constant_time_eq(
                sha256_hex(secret.as_bytes()).as_bytes(),
                expected.as_bytes(),
            )
        });
        if client.is_none() || secret.as_deref().is_none_or(str::is_empty) || !valid {
            let mut error =
                OAuthError::with_status("invalid_client", "client authentication failed", 401);
            error.basic = used_basic;
            return Err(error);
        }
        Ok(client.unwrap())
    }

    pub fn validate_authorize(
        &self,
        params: &BTreeMap<String, String>,
    ) -> Result<(AuthorizeRequest, Option<OAuthError>), String> {
        let client_id = params.get("client_id").map(String::as_str).unwrap_or("");
        let Some(client) = self.find_client(client_id) else {
            return Err("Unknown or revoked client_id.".to_string());
        };
        let redirect_uri = params.get("redirect_uri");
        let prefixes: Vec<String> = client
            .get("redirect_prefixes")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let Some(redirect_uri) = redirect_uri.filter(|uri| redirect_uri_allowed(uri, &prefixes))
        else {
            return Err("redirect_uri is not registered for this client.".to_string());
        };
        let state = params.get("state").cloned();
        if state.as_ref().is_some_and(|state| state.len() > 1024) {
            return Err("state is too long.".to_string());
        }
        let mut request = AuthorizeRequest {
            client,
            redirect_uri: redirect_uri.clone(),
            state,
            challenge: params.get("code_challenge").cloned().unwrap_or_default(),
            scope: "read".to_string(),
        };
        if params.get("response_type").map(String::as_str) != Some("code") {
            return Ok((
                request,
                Some(OAuthError::new(
                    "unsupported_response_type",
                    "response_type must be code",
                )),
            ));
        }
        if params.get("code_challenge_method").map(String::as_str) != Some("S256") {
            return Ok((
                request,
                Some(OAuthError::new(
                    "invalid_request",
                    "PKCE with code_challenge_method=S256 is required",
                )),
            ));
        }
        if !is_challenge(&request.challenge) {
            return Ok((
                request,
                Some(OAuthError::new(
                    "invalid_request",
                    "code_challenge must be a base64url S256 value",
                )),
            ));
        }
        let client_scopes: Vec<String> = request
            .client
            .get("scopes")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let scope_text = params
            .get("scope")
            .cloned()
            .unwrap_or_else(|| "read".to_string());
        let mut scope: Vec<&str> = scope_text.split_whitespace().collect();
        if scope.is_empty()
            || !scope
                .iter()
                .all(|item| client_scopes.iter().any(|held| held == item))
        {
            return Ok((
                request,
                Some(OAuthError::new(
                    "invalid_scope",
                    "only the read scope is available",
                )),
            ));
        }
        if let Some(resource) = params.get("resource") {
            let resource = resource.trim_end_matches('/');
            if resource != self.resource && resource != self.issuer {
                return Ok((
                    request,
                    Some(OAuthError::new("invalid_target", "unknown resource")),
                ));
            }
        }
        scope.sort_unstable();
        scope.dedup();
        request.scope = scope.join(" ");
        Ok((request, None))
    }

    pub fn error_redirect(&self, request: &AuthorizeRequest, error: &OAuthError) -> String {
        let mut pairs = vec![
            ("error".to_string(), error.error.clone()),
            ("error_description".to_string(), error.description.clone()),
        ];
        if let Some(state) = &request.state {
            pairs.push(("state".to_string(), state.clone()));
        }
        format!(
            "{}{}{}",
            request.redirect_uri,
            if request.redirect_uri.contains('?') {
                "&"
            } else {
                "?"
            },
            urlencode_pairs(&pairs)
        )
    }

    pub fn code_redirect(&self, request: &AuthorizeRequest) -> Result<String, StoreError> {
        let code = self.store.create_code(
            request
                .client
                .get("client_id")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            &request.redirect_uri,
            &request.challenge,
            &request.scope,
            self.config.code_ttl_seconds,
        )?;
        let mut pairs = vec![("code".to_string(), code)];
        if let Some(state) = &request.state {
            pairs.push(("state".to_string(), state.clone()));
        }
        Ok(format!(
            "{}{}{}",
            request.redirect_uri,
            if request.redirect_uri.contains('?') {
                "&"
            } else {
                "?"
            },
            urlencode_pairs(&pairs)
        ))
    }

    pub fn check_password(&self, password: Option<&str>) -> bool {
        let (data, _) = self.operator.get();
        let password_ok =
            password.is_some_and(|password| !password.is_empty() && password.len() <= 1024);
        let Some(data) = data.filter(|_| password_ok) else {
            let _ = hash_password("x");
            return false;
        };
        verify_password(&data["scrypt"], password.unwrap())
    }

    pub fn csrf_value(&self, cookie: &str, params: &BTreeMap<String, String>) -> String {
        let binding = serde_json::to_string(&serde_json::json!([
            params.get("client_id"),
            params.get("redirect_uri"),
            params.get("state"),
            params.get("code_challenge"),
            params.get("scope"),
        ]))
        .unwrap();
        crate::db::util::hex(&hmac_sha256(
            &self.csrf_key,
            format!("{cookie}|{binding}").as_bytes(),
        ))
    }

    pub fn consent_page(
        &self,
        request: &AuthorizeRequest,
        params: &BTreeMap<String, String>,
        csrf: &str,
        message: &str,
    ) -> String {
        let mut hidden = String::new();
        for key in [
            "response_type",
            "client_id",
            "redirect_uri",
            "state",
            "code_challenge",
            "code_challenge_method",
            "scope",
            "resource",
        ] {
            if let Some(value) = params.get(key) {
                hidden.push_str(&format!(
                    "<input type=\"hidden\" name=\"{key}\" value=\"{}\">",
                    html_escape(value)
                ));
            }
        }
        let name = request
            .client
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                request
                    .client
                    .get("client_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            });
        let host = split_url(&request.redirect_uri)
            .map(|(_, netloc, _)| netloc)
            .unwrap_or_default();
        let note = if message.is_empty() {
            String::new()
        } else {
            format!("<p class=\"err\">{}</p>", html_escape(message))
        };
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Homelab MCP: authorize</title>\n\
<style>body{{font:16px system-ui,sans-serif;max-width:28rem;margin:3rem auto;padding:0 1rem;color:#222}}\n\
.box{{border:1px solid #ccc;border-radius:8px;padding:1.25rem}}input[type=password]{{width:100%;padding:.5rem;\n\
font-size:1rem;box-sizing:border-box}}button{{padding:.55rem 1rem;font-size:1rem;margin-top:1rem;margin-right:.5rem}}\n\
.err{{color:#b00020}}code{{background:#f3f3f3;padding:0 .25rem}}</style></head><body><div class=\"box\">\n\
<h1 style=\"font-size:1.25rem\">Allow read-only access?</h1>\n\
<p><b>{}</b> wants <b>read-only</b> access to the Homelab PostgreSQL MCP server\n\
(<code>{}</code>). It can run SELECT queries and list tables. It cannot change data.</p>\n\
<p>You will be returned to <code>{}</code>.</p>{}\n\
<form method=\"post\" action=\"/oauth/authorize\" autocomplete=\"off\">{}\n\
<input type=\"hidden\" name=\"csrf\" value=\"{}\">\n\
<label for=\"pw\">Operator password</label><input id=\"pw\" type=\"password\" name=\"password\" autofocus>\n\
<button type=\"submit\" name=\"decision\" value=\"allow\">Allow read-only access</button>\n\
<button type=\"submit\" name=\"decision\" value=\"deny\">Deny</button></form></div></body></html>",
            html_escape(name),
            html_escape(&self.resource),
            html_escape(&host),
            note,
            hidden,
            csrf,
        )
    }

    pub fn form_action_sources(&self) -> String {
        let mut sources: Vec<String> = vec!["'self'".to_string()];
        let (data, _) = self.clients.get();
        if let Some(clients) = data
            .as_ref()
            .and_then(|data| data.get("clients"))
            .and_then(Value::as_array)
        {
            let mut origins: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            for client in clients {
                if let Some(prefixes) = client.get("redirect_prefixes").and_then(Value::as_array) {
                    for prefix in prefixes.iter().filter_map(Value::as_str) {
                        if let Some((scheme, netloc, _)) = split_url(prefix) {
                            origins.insert(format!("{scheme}://{netloc}"));
                        }
                    }
                }
            }
            sources.extend(origins);
        }
        sources.join(" ")
    }

    pub fn token(
        &self,
        headers: &[(String, String)],
        form: &BTreeMap<String, String>,
    ) -> Result<Value, StoreError> {
        let client = self.authenticate_client(headers, form)?;
        let client_id = client
            .get("client_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (access, refresh, scope) = match form.get("grant_type").map(String::as_str) {
            Some("authorization_code") => self.store.exchange_code(
                &client_id,
                form.get("code").map(String::as_str),
                form.get("redirect_uri").map(String::as_str),
                form.get("code_verifier").map(String::as_str),
                self.config.access_ttl_seconds,
                self.refresh_ttl,
            )?,
            Some("refresh_token") => self.store.refresh(
                &client_id,
                form.get("refresh_token").map(String::as_str),
                form.get("scope").map(String::as_str),
                self.config.access_ttl_seconds,
                self.refresh_ttl,
            )?,
            _ => {
                return Err(StoreError::OAuth(OAuthError::new(
                    "unsupported_grant_type",
                    "grant_type must be authorization_code or refresh_token",
                )))
            }
        };
        Ok(serde_json::json!({
            "access_token": access,
            "token_type": "Bearer",
            "expires_in": self.config.access_ttl_seconds,
            "refresh_token": refresh,
            "scope": scope,
        }))
    }

    pub fn revoke(
        &self,
        headers: &[(String, String)],
        form: &BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        let client = self.authenticate_client(headers, form)?;
        let client_id = client
            .get("client_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        self.store
            .revoke_token(client_id, form.get("token").map(String::as_str))?;
        Ok(())
    }

    pub fn authenticate_bearer(&self, credential: &str) -> Option<Principal> {
        if !credential.starts_with(ACCESS_PREFIX) {
            return None;
        }
        let (grant_id, client_id, scope) = self.store.lookup_access(credential)?;
        let client = self.find_client(&client_id)?;
        let name = client
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(&client_id);
        Some(Principal {
            token_id: format!("oauth-{}", &grant_id[..12.min(grant_id.len())]),
            name: format!("oauth:{name}"),
            scopes: scope.split_whitespace().map(str::to_string).collect(),
            subject: Some(format!("oauth:{client_id}")),
        })
    }
}

/// DualAuth: OAuth access tokens (hmcpat_...) are checked against
/// the OAuth store; everything else against the token file.
pub struct DualAuth {
    pub static_auth: std::sync::Arc<crate::db::auth::BearerTokenAuth>,
    pub oauth: Option<std::sync::Arc<OAuthServer>>,
}

impl crate::db::app::Authenticator for DualAuth {
    fn authenticate(&self, headers: &[(String, String)]) -> Option<Principal> {
        if let Some(oauth) = &self.oauth {
            if let Some(header) = header_get(headers, "Authorization") {
                let (scheme, credential) = match header.split_once(' ') {
                    Some((scheme, credential)) => (scheme, credential),
                    None => (header, ""),
                };
                if scheme.eq_ignore_ascii_case("bearer")
                    && credential.trim().starts_with(ACCESS_PREFIX)
                {
                    return oauth.authenticate_bearer(credential.trim());
                }
            }
        }
        self.static_auth.authenticate(headers)
    }

    fn error(&self) -> Option<String> {
        self.static_auth.error()
    }
}
