//! Studio API and preview receipts through the real HTTP handlers.

use super::*;
use std::net::{Ipv4Addr, Shutdown};

fn server() -> ApiServer {
    let catalog = Catalog::load(&json!({
        "projects":[{
            "node":"fixture","project":"preview","revision":"a".repeat(40),
            "repository":"/owned-fixture/repo","directory":"dist"
        }]
    }))
    .unwrap();
    ApiServer {
        service: Service {
            store: Store::new("invalid offline-fixture dsn".into()),
            catalog,
            preview_origin: "https://preview.invalid".into(),
            signing_key: b"fixture-preview-signing-key".to_vec(),
        },
        authorization: b"Bearer fixture-token".to_vec(),
    }
}

fn exchange(raw: &str, handler: impl FnOnce(&Request, &mut TcpStream)) -> (String, String) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    client
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    client.write_all(raw.as_bytes()).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let request = read_request(&mut socket).unwrap();
    handler(&request, &mut socket);
    drop(socket);
    let mut reply = String::new();
    client.read_to_string(&mut reply).unwrap();
    let (headers, body) = reply.split_once("\r\n\r\n").unwrap();
    (headers.to_string(), body.to_string())
}

fn list_request(path: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nAuthorization: Bearer fixture-token\r\nForge-Request-Id: fixture-request\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: game.project.list\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len(),
    )
}

#[test]
fn authorized_project_listing_returns_the_catalog_and_correlation() {
    let server = server();
    let body = r#"{"kind":"game_project_list","request_id":"fixture-request"}"#;
    for path in ["/v1/dispatch", "/forge/v1/dispatch"] {
        let (headers, body) = exchange(&list_request(path, body), |request, stream| {
            api_handle(&server, request, stream)
        });
        assert!(headers.starts_with("HTTP/1.1 200 OK"));
        assert!(headers.contains("Content-Type: application/json"));
        assert!(headers.contains("X-Content-Type-Options: nosniff"));
        let reply: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            reply,
            json!({
                "kind":"game_projects_listed","request_id":"fixture-request",
                "projects":[{
                    "node":"fixture","project":"preview","revision":"a".repeat(40),
                    "profiles":["static-web"]
                }]
            })
        );
    }
}

#[test]
fn invalid_envelopes_and_credentials_return_their_original_failure_class() {
    let server = server();
    let body = r#"{"kind":"game_project_list","request_id":"fixture-request"}"#;
    let valid = list_request("/v1/dispatch", body);
    for (raw, status, code, id) in [
        (
            list_request("/unknown", body),
            404,
            "not_found",
            Value::Null,
        ),
        (
            valid.replace("fixture-token", "invalid-token"),
            401,
            "unauthorized",
            Value::Null,
        ),
        (
            valid.replace(
                "Authorization: Bearer fixture-token",
                "Authorization: Bearer fixture-token\r\nAuthorization: Bearer fixture-token",
            ),
            401,
            "unauthorized",
            Value::Null,
        ),
        (
            valid.replace(
                "Forge-Request-Id: fixture-request",
                "Forge-Request-Id: invalid,request",
            ),
            400,
            "invalid_request",
            Value::Null,
        ),
        (
            valid.replace("Forge-Contract-Version: 1", "Forge-Contract-Version: 2"),
            400,
            "invalid_request",
            json!("fixture-request"),
        ),
        (
            valid.replace("Content-Type: application/json", "Content-Type: text/plain"),
            400,
            "invalid_request",
            json!("fixture-request"),
        ),
        (
            list_request(
                "/v1/dispatch",
                r#"{"kind":"game_project_list","kind":"game_project_list","request_id":"fixture-request"}"#,
            ),
            400,
            "invalid_request",
            json!("fixture-request"),
        ),
        (
            list_request(
                "/v1/dispatch",
                r#"{"kind":"game_project_list","request_id":"different"}"#,
            ),
            400,
            "invalid_request",
            json!("fixture-request"),
        ),
    ] {
        let (headers, body) =
            exchange(&raw, |request, stream| api_handle(&server, request, stream));
        assert_eq!(
            headers
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap(),
            status
        );
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"kind":"game_failed","request_id":id,"code":code})
        );
    }
}

#[test]
fn unavailable_preview_returns_csp_and_omits_the_head_body() {
    let server = PreviewServer {
        artifact_directory: PathBuf::from("/owned-fixture/no-artifacts"),
        signing_key: b"fixture-preview-signing-key".to_vec(),
    };
    for method in ["GET", "HEAD"] {
        let raw = format!("{method} /preview/digest/invalid/index.html HTTP/1.1\r\n\r\n");
        let (headers, body) = exchange(&raw, |request, stream| {
            preview_handle(&server, request, stream)
        });
        assert!(headers.starts_with("HTTP/1.1 404 Not Found"));
        assert!(headers.contains("Content-Security-Policy: "));
        assert!(headers.contains("Referrer-Policy: no-referrer"));
        assert!(headers.contains("Content-Length: 19"));
        assert_eq!(
            body,
            if method == "HEAD" {
                ""
            } else {
                "Preview unavailable"
            }
        );
    }
}
