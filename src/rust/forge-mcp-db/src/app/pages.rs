//! Signed result pagination and response budgets for MCP read tools.

use super::{json_value, tool_error, McpApp, ResultView};
use crate::auth::Principal;
use crate::backend::{Cell, ToolError};
use crate::util::{epoch_now, hmac_sha256, sha256_hex};
use serde_json::{json, Value};

impl McpApp {
    pub(super) fn page_args(&self, arguments: &Value, view: ResultView) -> Result<i64, ToolError> {
        let size = arguments.get("page_size").cloned().unwrap_or(Value::from(
            if view == ResultView::Full {
                self.config.default_page_size
            } else {
                self.config.default_page_size.min(10)
            },
        ));
        match size.as_i64() {
            Some(value) if !size.is_f64() && value >= 1 => Ok(value.min(self.config.max_rows)),
            _ => Err(ToolError(
                "page_size must be a positive integer".to_string(),
            )),
        }
    }

    pub(super) fn binding(&self, tool: &str, principal: &Principal, subject: &Value) -> String {
        let material = serde_json::to_string(&json!([tool, principal.token_id, subject])).unwrap();
        sha256_hex(material.as_bytes())[..32].to_string()
    }

    fn make_cursor(&self, binding: &str, offset: i64) -> String {
        use base64::Engine;
        let payload = serde_json::to_string(&json!({
            "v": 1, "b": binding, "o": offset,
            "e": epoch_now() as i64 + self.config.cursor_ttl_seconds,
        }))
        .unwrap();
        let mac = hmac_sha256(&self.cursor_key, payload.as_bytes());
        let encode = |data: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data);
        format!("{}.{}", encode(payload.as_bytes()), encode(&mac))
    }

    pub(super) fn read_cursor(
        &self,
        cursor: Option<&Value>,
        binding: &str,
    ) -> Result<i64, ToolError> {
        let Some(cursor) = cursor else {
            return Ok(0);
        };
        if cursor.is_null() {
            return Ok(0);
        }
        let invalid = || ToolError("invalid cursor".to_string());
        let Some(cursor) = cursor.as_str() else {
            return Err(invalid());
        };
        if cursor.len() > 512 || cursor.matches('.').count() != 1 {
            return Err(invalid());
        }
        use base64::Engine;
        let decode = |text: &str| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(text)
                .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(text))
        };
        let (payload_part, mac_part) = cursor.split_once('.').unwrap();
        let (Ok(payload), Ok(mac)) = (decode(payload_part), decode(mac_part)) else {
            return Err(invalid());
        };
        let expected = hmac_sha256(&self.cursor_key, &payload);
        if !crate::util::constant_time_eq(&mac, &expected) {
            return Err(ToolError(
                "invalid or expired cursor (cursors do not survive a server restart)".to_string(),
            ));
        }
        let data: Value = serde_json::from_slice(&payload).map_err(|_| invalid())?;
        if data.get("b").and_then(Value::as_str) != Some(binding) {
            return Err(ToolError(
                "cursor does not match this request; resend the same arguments with it".to_string(),
            ));
        }
        if data.get("e").and_then(Value::as_i64).unwrap_or(0) < epoch_now() as i64 {
            return Err(ToolError(
                "cursor expired; start again without a cursor".to_string(),
            ));
        }
        let offset = data.get("o").and_then(Value::as_i64);
        match offset {
            Some(value) if (0..=self.config.max_offset).contains(&value) => Ok(value),
            _ => Err(invalid()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn rows_result(
        &self,
        columns: Vec<String>,
        rows: Vec<Vec<Cell>>,
        has_more: bool,
        offset: i64,
        page_size: Option<i64>,
        binding: Option<&str>,
        view: ResultView,
    ) -> Value {
        let mut data: Vec<Value> = rows
            .iter()
            .map(|row| {
                let cells = row
                    .iter()
                    .map(|cell| json_value(cell, self.config.max_cell_chars));
                if view == ResultView::Full {
                    Value::Object(columns.iter().cloned().zip(cells).collect())
                } else {
                    Value::Array(cells.collect())
                }
            })
            .collect();
        let original_len = data.len();
        let budget = if view == ResultView::Full {
            self.config.max_response_bytes
        } else {
            self.config.max_response_bytes.min(8192)
        };
        loop {
            let more = has_more || data.len() < original_len;
            let following = offset + data.len() as i64;
            let cursor = binding
                .filter(|_| more && following <= self.config.max_offset)
                .map(|binding| self.make_cursor(binding, following));
            let payload = if view == ResultView::Full {
                json!({
                    "columns": columns, "rows": data, "row_count": data.len(),
                    "offset": offset, "page_size": page_size.unwrap_or(data.len() as i64),
                    "has_more": more, "truncated": more, "next_cursor": cursor,
                })
            } else {
                let mut page = json!({"columns": columns, "rows": data});
                if let Some(cursor) = cursor {
                    page["next_cursor"] = json!(cursor);
                } else if more {
                    page["truncated"] = json!(true);
                }
                page
            };
            if payload.to_string().len() <= budget {
                return view.result(payload);
            }
            if data.len() <= 1 {
                return tool_error("One row exceeds the result budget. Select fewer fields or request a slice of a large value.");
            }
            data.truncate(data.len() / 2);
        }
    }
}

#[cfg(test)]
#[path = "pages_test.rs"]
mod tests;
