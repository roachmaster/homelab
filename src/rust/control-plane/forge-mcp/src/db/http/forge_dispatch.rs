//! Authenticated HTTP projection for the existing Forge dispatch gateway.

use super::server::Conn;
use crate::db::auth::{header_get, header_get_all};
use crate::db::dispatch_wire;
use serde_json::json;
use std::sync::Arc;

impl Conn {
    pub(super) fn forge_dispatch(&mut self) {
        // Reject ambiguous framing before the shared body reader consumes it.
        let lengths = header_get_all(&self.headers, "Content-Length");
        let length = match lengths.as_slice() {
            [] => Some(0),
            [length] if length.bytes().all(|byte| byte.is_ascii_digit()) => {
                length.parse::<usize>().ok()
            }
            _ => None,
        };
        if length.is_none()
            || header_get(&self.headers, "Transfer-Encoding").is_some()
            || header_get(&self.headers, "Expect").is_some()
        {
            self.close_connection = true;
            self.body_cache = Some((None, Some("invalid")));
            self.send_json(400, Some(&json!({"error": "invalid_request_framing"})), &[]);
            return;
        }
        if length.is_some_and(|length| length > dispatch_wire::BODY_LIMIT) {
            self.close_connection = true;
            self.body_cache = Some((None, Some("too_large")));
            self.send_json(413, Some(&json!({"error": "request_too_large"})), &[]);
            return;
        }
        let app = Arc::clone(&self.app);
        if app.config.postgres_admin.is_none() {
            self.send_json(404, Some(&json!({"error": "not_found"})), &[]);
            return;
        }
        if !self.admit_origin() {
            return;
        }
        if ["Host", "Origin", "Authorization"]
            .iter()
            .any(|name| header_get_all(&self.headers, name).len() > 1)
        {
            self.send_json(
                400,
                Some(&json!({"error": "ambiguous_request_headers"})),
                &[],
            );
            return;
        }
        if !self.admit() {
            return;
        }
        let Some(principal) = self.authenticate() else {
            return;
        };
        if self.method != "POST"
            && !(app.postgres_rows_enabled()
                && matches!(self.method.as_str(), "GET" | "PATCH" | "DELETE"))
        {
            self.send_json(
                405,
                Some(&json!({"error": "method_not_allowed"})),
                &[("Allow", app.postgres_methods().into())],
            );
            return;
        }
        let body = if self.method == "GET" {
            if length != Some(0) {
                self.close_connection = true;
                self.send_json(400, Some(&json!({"error": "unexpected_request_body"})), &[]);
                return;
            }
            Vec::new()
        } else {
            let content_type = header_get_all(&self.headers, "Content-Type");
            if content_type.as_slice() != ["application/json"] {
                self.send_json(
                    415,
                    Some(&json!({"error": "expected_application_json"})),
                    &[],
                );
                return;
            }
            let (body, _) = self.consume_body();
            let Some(body) = body else {
                self.send_json(400, Some(&json!({"error": "invalid_request_body"})), &[]);
                return;
            };
            body
        };
        let query = self.path.split_once('?').map(|(_, query)| query);
        let result = app.postgres_dispatch(&principal, &self.method, query, &self.headers, &body);
        let mut headers = if result.status == 405 {
            vec![("Allow", app.postgres_methods().into())]
        } else {
            Vec::new()
        };
        if let Some(header) = result.header {
            headers.push(("Forge-Request-Id", header.request_id().into()));
            if let Some(id) = header.correlation_id() {
                headers.push(("Forge-Correlation-Id", id.into()));
            }
        }
        self.send_json(result.status, Some(&result.body), &headers);
    }
}
