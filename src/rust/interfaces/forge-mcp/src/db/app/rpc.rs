//! JSON-RPC method dispatch and read-only SQL/task/presence/drive-packet tool handlers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::protocol::{
    error_response, heartbeat_tool_json, is_falsy, json_value, result_response, tool_error,
    tool_scopes, tools_json, Authenticator, ResultView, Slots, PROTOCOL_VERSIONS, SERVER_NAME,
    SERVER_VERSION,
};
use crate::db::auth::{FailureLimiter, Principal};
use crate::db::backend::{Backend, Cell, Param};
use crate::db::config::Config;
use crate::db::sql_guard::{check_read_only, first_word, strip_literals, GuardError};

const TABLES_FROM: &str = "
FROM information_schema.tables AS t
JOIN pg_catalog.pg_namespace AS n ON n.nspname = t.table_schema
JOIN pg_catalog.pg_class AS c ON c.relnamespace = n.oid AND c.relname = t.table_name
WHERE pg_catalog.has_schema_privilege(n.oid, 'USAGE')
  AND pg_catalog.has_any_column_privilege(c.oid, 'SELECT')
  AND table_schema NOT IN ('pg_catalog', 'information_schema')
  AND ($1::text IS NULL OR table_schema = $1::text)
ORDER BY table_schema, table_name
LIMIT $2 OFFSET $3
";
const COLUMNS_FROM: &str = "
FROM information_schema.columns AS cols
JOIN pg_catalog.pg_namespace AS n ON n.nspname = cols.table_schema
JOIN pg_catalog.pg_class AS c ON c.relnamespace = n.oid AND c.relname = cols.table_name
WHERE table_schema = $1 AND table_name = $2
  AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
  AND pg_catalog.has_column_privilege(c.oid, cols.ordinal_position::smallint, 'SELECT')
ORDER BY ordinal_position
";

const PAGEABLE_FIRST: [&str; 4] = ["select", "with", "values", "table"];

pub struct McpApp {
    pub config: Arc<Config>,
    pub auth: Arc<dyn Authenticator>,
    pub backend: Backend,
    pub(super) postgres_admin: Option<forge_postgres::task::AdminTask>,
    pub(super) postgres_rows: Option<forge_postgres::task::CrudTask>,
    task_reader: Option<crate::db::task_read::TaskReader>,
    task_controls: Option<crate::db::task_control::Controls>,
    task_submitter: Option<crate::db::task_submit::Submitter>,
    drive_packet_notifier: Option<crate::db::drive_packet::Notifier>,
    pub limiter: Arc<FailureLimiter>,
    pub login_limiter: Arc<FailureLimiter>,
    pub(super) slots: Slots,
    pub(super) cursor_key: [u8; 32],
    /// Presence provider; wired in the presence increment.
    pub presence: Option<Arc<crate::db::presence::PresenceProvider>>,
    /// OAuth server; None when OAuth is disabled or failed to open.
    pub oauth: Option<Arc<crate::db::oauth::OAuthServer>>,
}

impl McpApp {
    pub fn new(
        config: Arc<Config>,
        auth: Arc<dyn Authenticator>,
        backend: Backend,
        limiter: Arc<FailureLimiter>,
    ) -> Self {
        let login = &config.oauth.login_rate_limit;
        let task_controls = config
            .task_control
            .clone()
            .map(crate::db::task_control::Controls::new);
        let task_submitter = config
            .task_submit
            .clone()
            .map(crate::db::task_submit::Submitter::new);
        let drive_packet_notifier = config
            .drive_packet_notify
            .clone()
            .map(crate::db::drive_packet::Notifier::new);
        let postgres_admin = config
            .postgres_admin
            .as_ref()
            .and_then(crate::db::postgres_admin::Config::assemble_admin);
        let postgres_rows = config
            .postgres_admin
            .as_ref()
            .and_then(crate::db::postgres_admin::Config::assemble_rows);
        McpApp {
            postgres_admin,
            postgres_rows,
            login_limiter: Arc::new(FailureLimiter::new(
                login.failures,
                login.window_seconds,
                login.lockout_seconds,
                login.global_failures_per_minute,
            )),
            slots: Slots::new(config.max_concurrent_queries),
            cursor_key: crate::db::util::random_bytes(32)
                .try_into()
                .expect("32 bytes"),
            config,
            auth,
            backend,
            task_reader: None,
            task_controls,
            task_submitter,
            drive_packet_notifier,
            limiter,
            presence: None,
            oauth: None,
        }
    }

    /// Select an already-created task read capability. Other tools retain their
    /// own backend; this does not bypass authentication, admission or formatting.
    pub fn with_task_reader(mut self, task_reader: crate::db::task_read::TaskReader) -> Self {
        self.task_reader = Some(task_reader);
        self
    }

    /// Select the runner transport for configured submission without changing admission.
    pub fn with_task_submission_client(mut self, client: Arc<crate::db::SubmitClient>) -> Self {
        if let Some(submitter) = &mut self.task_submitter {
            submitter.bind(client);
        }
        self
    }

    /// Substitute the Drive-packet notification transport without changing grant checks.
    pub fn with_drive_packet_client(mut self, client: Arc<crate::db::SubmitClient>) -> Self {
        if let Some(notifier) = &mut self.drive_packet_notifier {
            notifier.bind(client);
        }
        self
    }

    /// Substitute the control transport without changing subject or operation checks.
    pub fn with_task_control_client(mut self, client: Arc<crate::db::SubmitClient>) -> Self {
        if let Some(controls) = &mut self.task_controls {
            controls.client = client;
        }
        self
    }

    fn can_submit(&self, principal: &Principal) -> bool {
        self.task_submitter
            .as_ref()
            .is_some_and(|submitter| submitter.discoverable(principal))
    }

    fn can_notify_drive_packet(&self, principal: &Principal) -> bool {
        self.drive_packet_notifier
            .as_ref()
            .is_some_and(|notifier| notifier.discoverable(principal))
    }

    /// handle_rpc(): a JSON-RPC response, or None for notifications.
    pub fn handle_rpc(&self, message: &Value, principal: &Principal) -> Option<Value> {
        let Some(object) = message.as_object() else {
            return Some(error_response(Value::Null, -32600, "Invalid Request"));
        };
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || !object.get("method").is_some_and(Value::is_string)
        {
            return Some(error_response(
                object.get("id").cloned().unwrap_or(Value::Null),
                -32600,
                "Invalid Request",
            ));
        }
        let method = object["method"].as_str().unwrap();
        let request_id = object.get("id").cloned().unwrap_or(Value::Null);
        let is_notification = !object.contains_key("id");
        let params_raw = object.get("params").cloned().unwrap_or(Value::Null);
        let params = if is_falsy(&params_raw) {
            Value::Object(Map::new())
        } else {
            params_raw
        };
        if !params.is_object() {
            return if is_notification {
                None
            } else {
                Some(error_response(
                    request_id,
                    -32602,
                    "params must be an object",
                ))
            };
        }
        if is_notification {
            return None;
        }
        match method {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str);
                let version = match requested {
                    Some(value) if PROTOCOL_VERSIONS.contains(&value) => value,
                    _ => PROTOCOL_VERSIONS[0],
                };
                let title = if self.can_submit(principal) || self.can_notify_drive_packet(principal)
                {
                    "Homelab Forge MCP"
                } else {
                    "Homelab PostgreSQL (read-only)"
                };
                Some(result_response(
                    request_id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {"tools": {"listChanged": false}},
                        "serverInfo": {"name": SERVER_NAME, "title": title,
                                       "version": SERVER_VERSION},
                        "instructions": "Start with get_task(id). Request section=assignment or metadata when needed. Use query for specific fields or events. Follow next_cursor for more rows.",
                    }),
                ))
            }
            "ping" => Some(result_response(request_id, json!({}))),
            "tools/list" => {
                let mut tools = tools_json();
                if self
                    .presence
                    .as_ref()
                    .is_some_and(|presence| presence.is_mapped(Some(principal)))
                {
                    tools.as_array_mut().unwrap().push(heartbeat_tool_json());
                }
                if let Some(controls) = &self.task_controls {
                    tools
                        .as_array_mut()
                        .unwrap()
                        .extend(controls.tools(principal));
                }
                if self.can_submit(principal) {
                    tools
                        .as_array_mut()
                        .unwrap()
                        .push(crate::db::task_submit::tool_json());
                }
                if self.can_notify_drive_packet(principal) {
                    tools
                        .as_array_mut()
                        .unwrap()
                        .push(crate::db::drive_packet::tool_json());
                }
                Some(result_response(request_id, json!({"tools": tools})))
            }
            "tools/call" => Some(result_response(
                request_id,
                self.call_tool(&params, principal),
            )),
            _ => Some(error_response(
                request_id,
                -32601,
                &format!("Method not found: {method}"),
            )),
        }
    }

    pub fn call_tool(&self, params: &Value, principal: &Principal) -> Value {
        let name_value = params.get("name").cloned().unwrap_or(Value::Null);
        let name = name_value.as_str().unwrap_or_default().to_string();
        let Some(scope) = tool_scopes(&name) else {
            let rendered = match &name_value {
                Value::String(text) => text.clone(),
                Value::Null => "None".to_string(),
                other => other.to_string(),
            };
            return tool_error(&format!("unknown tool: {rendered}"));
        };
        if !principal.has_scope(scope) {
            return tool_error("token lacks the required scope");
        }
        let mut arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
        if is_falsy(&arguments) {
            arguments = Value::Object(Map::new());
        }
        if name == "heartbeat" {
            let keys_ok = params.as_object().is_some_and(|object| {
                object
                    .keys()
                    .all(|key| ["name", "arguments", "_meta"].contains(&key.as_str()))
            });
            if !keys_ok {
                return tool_error("heartbeat does not accept identity or other parameters");
            }
            arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or(Value::Object(Map::new()));
        }
        if !arguments.is_object() {
            return tool_error("arguments must be an object");
        }
        let view =
            match ResultView::parse(arguments.as_object_mut().unwrap().remove("view").as_ref()) {
                Ok(view) => view,
                Err(message) => return tool_error(message),
            };
        let started = Instant::now();
        let Some(_slot) = self.slots.acquire(Duration::from_secs(2)) else {
            return tool_error("server is busy; retry shortly");
        };
        let outcome = match name.as_str() {
            "query" => self.tool_query(&arguments, principal, view),
            "list_tables" => self.tool_list_tables(&arguments, principal, view),
            "describe_table" => self.tool_describe_table(&arguments, principal, view),
            "get_task" => self.tool_task(&arguments, view),
            "heartbeat" => self.tool_heartbeat(&arguments, principal, view),
            "forge.work_cancel" | "forge.decide" => self
                .task_controls
                .as_ref()
                .ok_or_else(|| "task control is not granted".to_owned())
                .and_then(|controls| controls.execute(&name, principal, &arguments))
                .map(|receipt| view.result(receipt)),
            crate::WORK_SUBMIT_TOOL => self
                .task_submitter
                .as_ref()
                .ok_or_else(|| "task submission is not enabled".to_string())
                .and_then(|submitter| submitter.submit(principal, &arguments))
                .map(|receipt| view.result(receipt)),
            crate::DRIVE_PACKET_NOTIFY_TOOL => self
                .drive_packet_notifier
                .as_ref()
                .ok_or_else(|| "drive packet notification is not enabled".to_string())
                .and_then(|notifier| notifier.notify(principal, &arguments))
                .map(|receipt| view.result(receipt)),
            _ => unreachable!(),
        };
        let (result, status) = match outcome {
            Ok(value) => (value, "ok"),
            Err(message) => (tool_error(&message), "error"),
        };
        eprintln!(
            "tool={} token={} status={} ms={}",
            name,
            principal.token_id,
            status,
            started.elapsed().as_millis()
        );
        result
    }

    fn tool_heartbeat(
        &self,
        arguments: &Value,
        principal: &Principal,
        view: ResultView,
    ) -> Result<Value, String> {
        if arguments
            .as_object()
            .is_some_and(|object| !object.is_empty())
        {
            return Err("heartbeat accepts only an optional view".to_string());
        }
        let Some(presence) = &self.presence else {
            return Err("connection presence is not enabled".to_string());
        };
        let result = presence.heartbeat(principal).map_err(|error| error.0)?;
        Ok(view.result(if view == ResultView::Full {
            result
        } else {
            json!({"state": result["state"]})
        }))
    }

    // --- pagination -------------------------------------------------

    fn tool_task(&self, arguments: &Value, view: ResultView) -> Result<Value, String> {
        let outcome = match &self.task_reader {
            Some(reader) => reader.dispatch(arguments),
            None => crate::db::task_read::dispatch(&self.backend, arguments),
        }
        .map_err(|error| error.0)?;
        let row = outcome.rows.first().ok_or("task not found")?;
        let result = outcome
            .columns
            .iter()
            .cloned()
            .zip(
                row.iter()
                    .map(|cell| json_value(cell, self.config.max_cell_chars)),
            )
            .collect();
        Ok(view.result(Value::Object(result)))
    }

    // --- tools ------------------------------------------------------

    fn tool_query(
        &self,
        arguments: &Value,
        principal: &Principal,
        view: ResultView,
    ) -> Result<Value, String> {
        if arguments
            .as_object()
            .unwrap()
            .keys()
            .any(|key| !["sql", "page_size", "cursor"].contains(&key.as_str()))
        {
            return Err("unexpected arguments (use sql, page_size, cursor)".to_string());
        }
        let sql = check_read_only(arguments.get("sql").and_then(Value::as_str))
            .map_err(|error: GuardError| error.0)?;
        let page_size = self.page_args(arguments, view).map_err(|error| error.0)?;
        let stripped = strip_literals(&sql).map_err(|error: GuardError| error.0)?;
        let first = first_word(&stripped).unwrap_or_default().to_lowercase();
        let pageable = PAGEABLE_FIRST.contains(&first.as_str());
        let cursor = arguments.get("cursor");
        let (binding, offset) = if pageable {
            let binding = self.binding("query", principal, &json!([sql, page_size]));
            let offset = self
                .read_cursor(cursor, &binding)
                .map_err(|error| error.0)?;
            (Some(binding), offset)
        } else if cursor.is_some() {
            let offset = self
                .read_cursor(cursor, "unpageable")
                .map_err(|error| error.0)?;
            (None, offset)
        } else {
            (None, 0)
        };
        let outcome = self
            .backend
            .run(&sql, &[], page_size, offset, pageable)
            .map_err(|error| error.0)?;
        Ok(self.rows_result(
            outcome.columns,
            outcome.rows,
            outcome.has_more,
            offset,
            Some(page_size),
            binding.as_deref(),
            view,
        ))
    }

    fn tool_list_tables(
        &self,
        arguments: &Value,
        principal: &Principal,
        view: ResultView,
    ) -> Result<Value, String> {
        let schema = arguments.get("schema").cloned().unwrap_or(Value::Null);
        let keys_ok = arguments
            .as_object()
            .unwrap()
            .keys()
            .all(|key| ["schema", "page_size", "cursor"].contains(&key.as_str()));
        if !keys_ok || !(schema.is_null() || schema.is_string()) {
            return Err("arguments are schema (string), page_size and cursor".to_string());
        }
        let page_size = self.page_args(arguments, view).map_err(|error| error.0)?;
        let binding = self.binding("list_tables", principal, &json!([schema, page_size]));
        let offset = self
            .read_cursor(arguments.get("cursor"), &binding)
            .map_err(|error| error.0)?;
        let params = [
            Param::Text(schema.as_str().map(str::to_string)),
            Param::Int(page_size + 1),
            Param::Int(offset),
        ];
        let columns = if view == ResultView::Full {
            "table_schema, table_name, table_type"
        } else {
            "table_schema, table_name"
        };
        let sql = format!("SELECT {columns} {TABLES_FROM}");
        let outcome = self
            .backend
            .run(&sql, &params, page_size + 1, 0, false)
            .map_err(|error| error.0)?;
        let has_more = outcome.rows.len() as i64 > page_size;
        let rows: Vec<Vec<Cell>> = outcome.rows.into_iter().take(page_size as usize).collect();
        Ok(self.rows_result(
            outcome.columns,
            rows,
            has_more,
            offset,
            Some(page_size),
            Some(&binding),
            view,
        ))
    }

    fn tool_describe_table(
        &self,
        arguments: &Value,
        _principal: &Principal,
        view: ResultView,
    ) -> Result<Value, String> {
        let schema = arguments.get("schema");
        let table = arguments.get("table");
        let keys_ok = arguments
            .as_object()
            .unwrap()
            .keys()
            .all(|key| ["schema", "table"].contains(&key.as_str()));
        if !keys_ok || !schema.is_some_and(Value::is_string) || !table.is_some_and(Value::is_string)
        {
            return Err("schema and table must be strings".to_string());
        }
        let schema = schema.unwrap().as_str().unwrap();
        let table = table.unwrap().as_str().unwrap();
        let params = [
            Param::Text(Some(schema.to_string())),
            Param::Text(Some(table.to_string())),
        ];
        let columns = if view == ResultView::Full {
            "column_name, data_type, is_nullable, column_default"
        } else {
            "column_name, data_type"
        };
        let sql = format!("SELECT {columns} {COLUMNS_FROM}");
        let outcome = self
            .backend
            .run(&sql, &params, self.config.max_rows, 0, false)
            .map_err(|error| error.0)?;
        if outcome.rows.is_empty() {
            return Err(format!("no readable table {schema}.{table}"));
        }
        Ok(self.rows_result(
            outcome.columns,
            outcome.rows,
            outcome.has_more,
            0,
            None,
            None,
            view,
        ))
    }
}
