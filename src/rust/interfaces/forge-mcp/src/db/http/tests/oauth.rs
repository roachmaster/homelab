use serde_json::json;

use super::transport::application;
use crate::db::app::MCP_PATH;
use crate::db::http::test_support::oauth::*;

#[test]
fn consent_rejects_changed_binding_and_throttles_incorrect_operator_password() {
    let fixture = OAuthFixture::new(|_| application(false, 1).0);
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
    let fixture = OAuthFixture::new(|_| application(false, 1).0);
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
