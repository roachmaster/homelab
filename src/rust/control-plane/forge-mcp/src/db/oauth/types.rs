//! OAuth 2.1 configuration defaults, constants, redirect-prefix helpers, and error types.

use std::fmt;

use serde_json::Value;

pub const DEFAULT_CLIENTS_FILE: &str = "/etc/homelab-forge/mcp/oauth-clients.json";
pub const DEFAULT_OPERATOR_FILE: &str = "/etc/homelab-forge/mcp/operator.json";
pub const DEFAULT_STATE_DB: &str = "/var/lib/homelab-forge/mcp/oauth.sqlite3";
pub const SUPPORTED_SCOPES: [&str; 1] = ["read"];
pub const ACCESS_PREFIX: &str = "hmcpat_";
pub const REFRESH_PREFIX: &str = "hmcprt_";

pub fn google_redirect_prefixes() -> Vec<String> {
    let mut prefixes = Vec::new();
    for host in [
        "oauth-redirect.googleusercontent.com",
        "oauth-redirect-sandbox.googleusercontent.com",
        "oauth-redirect-test.googleusercontent.com",
    ] {
        for kind in ["r", "a"] {
            prefixes.push(format!("https://{host}/{kind}/"));
        }
    }
    prefixes
}

#[derive(Debug, Clone)]
pub struct OAuthError {
    pub error: String,
    pub description: String,
    pub status: u16,
    pub basic: bool,
}

impl OAuthError {
    pub fn new(error: &str, description: &str) -> Self {
        OAuthError {
            error: error.to_string(),
            description: description.to_string(),
            status: 400,
            basic: false,
        }
    }

    pub fn with_status(error: &str, description: &str, status: u16) -> Self {
        OAuthError {
            error: error.to_string(),
            description: description.to_string(),
            status,
            basic: false,
        }
    }

    pub fn body(&self) -> Value {
        let mut body = serde_json::json!({"error": self.error});
        if !self.description.is_empty() {
            body["error_description"] = Value::String(self.description.clone());
        }
        body
    }
}

impl fmt::Display for OAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.error, self.description)
    }
}

#[derive(Debug, Clone)]
pub struct OAuthFileError(pub String);

impl fmt::Display for OAuthFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
