//! The JSON-RPC application (`McpApp` in `mcp_server.py`): protocol
//! handling, the read-only tools, and HMAC-signed pagination
//! cursors. Transport lives in `http`; authentication is the
//! `Authenticator` trait (static tokens now, `DualAuth` with OAuth).

mod pages;
mod postgres;
mod protocol;
mod rpc;

#[cfg(test)]
mod tests;

pub(crate) use protocol::view_property;
pub use protocol::{
    error_response, heartbeat_tool_json, json_value, result_response, tool_error, tools_json,
    Authenticator, SlotGuard, Slots, MAX_BODY_BYTES, MCP_PATH, PRESENCE_PATH, PROTOCOL_VERSIONS,
    SERVER_NAME, SERVER_VERSION,
};
pub use rpc::McpApp;
