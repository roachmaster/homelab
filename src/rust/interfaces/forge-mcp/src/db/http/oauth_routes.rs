//! OAuth HTTP endpoints (`Handler.oauth_*` in mcp_server.py):
//! consent page rendering, CSRF binding, token/revocation form handling,
//! and HTML error pages.

use std::collections::BTreeMap;

use serde_json::json;

use super::server::Conn;
use crate::db::auth::header_get;
use crate::db::oauth::{html_escape, OAuthError, StoreError};

const CSRF_COOKIE: &str = "__Host-hmcp_csrf";

/// parse_params(): urlencoded fields, blanks kept, at most 64,
/// duplicates rejected.
pub fn parse_params(raw: &[u8]) -> Option<BTreeMap<String, String>> {
    let text = String::from_utf8(raw.to_vec()).ok()?;
    let mut fields = BTreeMap::new();
    let pairs: Vec<&str> = if text.is_empty() {
        Vec::new()
    } else {
        text.split('&').collect()
    };
    if pairs.len() > 64 {
        return None;
    }
    for pair in pairs {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = crate::db::oauth::unquote_plus(key);
        if fields.contains_key(&key) {
            return None;
        }
        fields.insert(key, crate::db::oauth::unquote_plus(value));
    }
    Some(fields)
}

pub fn error_page(message: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Homelab MCP</title></head>\
<body style=\"font:16px system-ui;max-width:28rem;margin:3rem auto\"><h1>Authorization error</h1>\
<p>{}</p></body></html>",
        html_escape(message)
    )
}

impl Conn {
    fn send_page(&mut self, status: u16, html: &str, extra: &[(&str, String)]) {
        self.consume_body();
        let sources = self
            .app
            .oauth
            .as_ref()
            .map(|oauth| oauth.form_action_sources())
            .unwrap_or_else(|| "'self'".to_string());
        let mut headers: Vec<(String, String)> = vec![
            ("Content-Type".into(), "text/html; charset=utf-8".into()),
            ("Content-Length".into(), html.len().to_string()),
            ("Cache-Control".into(), "no-store".into()),
            ("X-Content-Type-Options".into(), "nosniff".into()),
            (
                "Content-Security-Policy".into(),
                format!(
                    "default-src 'none'; style-src 'unsafe-inline'; form-action {sources}; \
                     frame-ancestors 'none'; base-uri 'none'"
                ),
            ),
            ("X-Frame-Options".into(), "DENY".into()),
            ("Referrer-Policy".into(), "same-origin".into()),
        ];
        for (key, value) in extra {
            headers.push((key.to_string(), value.clone()));
        }
        self.write_response(status, &headers, html.as_bytes());
    }

    fn send_redirect(&mut self, location: &str, extra: &[(&str, String)]) {
        let mut all: Vec<(&str, String)> = vec![
            ("Location", location.to_string()),
            ("Referrer-Policy", "no-referrer".to_string()),
        ];
        all.extend_from_slice(extra);
        self.send_json(302, None, &all);
    }

    fn csrf_cookie(&self) -> Option<String> {
        let header = header_get(&self.headers, "Cookie")?;
        for part in header.split(';') {
            let part = part.trim();
            if let Some((name, value)) = part.split_once('=') {
                if name.trim() == CSRF_COOKIE {
                    let value = value.trim().trim_matches('"');
                    if value.chars().count() == 43 {
                        return Some(value.to_string());
                    }
                }
            }
        }
        None
    }

    pub(super) fn oauth_authorize_get(&mut self) {
        let query = self.path.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params = parse_params(query.as_bytes());
        self.oauth_authorize(params, false);
    }

    fn oauth_authorize(&mut self, params: Option<BTreeMap<String, String>>, post: bool) {
        let oauth = self.app.oauth.clone().expect("oauth route guard");
        let Some(params) = params else {
            self.send_page(400, &error_page("Malformed or duplicate parameters."), &[]);
            return;
        };
        let (request, redirect_error) = match oauth.validate_authorize(&params) {
            Ok(outcome) => outcome,
            Err(message) => {
                self.send_page(400, &error_page(&message), &[]);
                return;
            }
        };
        if let Some(error) = redirect_error {
            let location = oauth.error_redirect(&request, &error);
            self.send_redirect(&location, &[]);
            return;
        }
        let cookie = self.csrf_cookie();
        if !post {
            let value = cookie
                .clone()
                .unwrap_or_else(|| crate::db::util::token_urlsafe(32));
            let set_cookie = format!(
                "{CSRF_COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=900"
            );
            let csrf = oauth.csrf_value(&value, &params);
            let page = oauth.consent_page(&request, &params, &csrf, "");
            self.send_page(200, &page, &[("Set-Cookie", set_cookie)]);
            return;
        }
        let clear = format!("{CSRF_COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0");
        let csrf_ok = match (&cookie, params.get("csrf")) {
            (Some(cookie), Some(supplied)) => crate::db::util::constant_time_eq(
                supplied.as_bytes(),
                oauth.csrf_value(cookie, &params).as_bytes(),
            ),
            _ => false,
        };
        if !csrf_ok {
            self.send_page(
                403,
                &error_page("Your session expired. Go back to the app and start again."),
                &[],
            );
            return;
        }
        let cookie = cookie.unwrap();
        if params.get("decision").map(String::as_str) == Some("deny") {
            let error = OAuthError::new("access_denied", "the operator denied access");
            let location = oauth.error_redirect(&request, &error);
            self.send_redirect(&location, &[("Set-Cookie", clear)]);
            return;
        }
        let key = self.client_key();
        let wait = self.app.login_limiter.retry_after(&key);
        if wait > 0 {
            self.send_page(
                429,
                &error_page(&format!(
                    "Too many failed sign-in attempts. Try again in {wait} seconds."
                )),
                &[("Retry-After", wait.to_string())],
            );
            return;
        }
        if params.get("decision").map(String::as_str) != Some("allow")
            || !oauth.check_password(params.get("password").map(String::as_str))
        {
            self.app.login_limiter.record_failure(&key);
            let csrf = oauth.csrf_value(&cookie, &params);
            let page = oauth.consent_page(&request, &params, &csrf, "Incorrect password.");
            self.send_page(401, &page, &[]);
            return;
        }
        self.app.login_limiter.record_success(&key);
        match oauth.code_redirect(&request) {
            Ok(location) => self.send_redirect(&location, &[("Set-Cookie", clear)]),
            Err(_) => self.send_page(500, &error_page("Authorization is unavailable."), &[]),
        }
    }

    pub(super) fn oauth_post(&mut self, route: &str) {
        let oauth = self.app.oauth.clone().expect("oauth route guard");
        let content_type = header_get(&self.headers, "Content-Type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let no_cache: &[(&str, String)] = &[("Pragma", "no-cache".to_string())];
        if content_type != "application/x-www-form-urlencoded" {
            if route == "/oauth/authorize" {
                self.send_page(415, &error_page("Unsupported form encoding."), &[]);
            } else {
                self.send_json(
                    400,
                    Some(&json!({
                        "error": "invalid_request",
                        "error_description": "use application/x-www-form-urlencoded",
                    })),
                    no_cache,
                );
            }
            return;
        }
        let (body, _) = self.consume_body();
        let Some(body) = body else {
            self.send_json(
                413,
                Some(&json!({
                    "error": "invalid_request",
                    "error_description": "request body not accepted",
                })),
                &[("Connection", "close".to_string())],
            );
            return;
        };
        if route == "/oauth/authorize" {
            self.oauth_authorize(parse_params(&body), true);
            return;
        }
        let Some(params) = parse_params(&body) else {
            self.send_json(
                400,
                Some(&json!({
                    "error": "invalid_request",
                    "error_description": "malformed or duplicate parameters",
                })),
                no_cache,
            );
            return;
        };
        let key = self.client_key();
        let wait = self.app.limiter.retry_after(&key);
        if wait > 0 {
            self.send_json(
                429,
                Some(&json!({"error": "slow_down"})),
                &[
                    ("Retry-After", wait.to_string()),
                    ("Pragma", "no-cache".to_string()),
                ],
            );
            return;
        }
        let headers = self.headers.clone();
        let outcome = if route == "/oauth/token" {
            oauth.token(&headers, &params).map(Some)
        } else {
            oauth.revoke(&headers, &params).map(|()| None)
        };
        match outcome {
            Ok(value) => self.send_json(200, value.as_ref(), no_cache),
            Err(StoreError::Db(message)) => {
                eprintln!("oauth store error: {message}");
                self.send_json(500, Some(&json!({"error": "server_error"})), no_cache);
            }
            Err(StoreError::OAuth(error)) => {
                let mut extra: Vec<(&str, String)> = vec![("Pragma", "no-cache".to_string())];
                if error.error == "invalid_client" {
                    self.app.limiter.record_failure(&key);
                    if error.basic {
                        extra.push((
                            "WWW-Authenticate",
                            "Basic realm=\"homelab-mcp\"".to_string(),
                        ));
                    }
                }
                let body = error.body();
                self.send_json(error.status, Some(&body), &extra);
            }
        }
    }
}
