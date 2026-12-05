//! Construct the public HTTP gateway. The query transport is selected before the
//! registry freezes; authentication, rate limits and optional services follow the
//! same configuration for the installed binary and component harness.
use super::{assemble_backend, assemble_backend_with};
use crate::{
    app::{Authenticator, McpApp},
    auth::{BearerTokenAuth, FailureLimiter},
    backend::QueryClient,
    config::Config,
    oauth::{DualAuth, OAuthServer},
    presence::create_provider,
};
use std::sync::Arc;

/// Configuration checks require healthy credentials. During normal startup a
/// faulty OAuth store can be reported while valid static credentials still work.
pub fn assemble_gateway(
    config: Arc<Config>,
    check_config: bool,
    query_client: Option<Arc<QueryClient>>,
    mut warn: impl FnMut(&str),
) -> Result<Arc<McpApp>, String> {
    let presence = create_provider(&config.presence)
        .map_err(|error| format!("presence unavailable: {error}"))?
        .map(Arc::new);
    let static_auth = Arc::new(BearerTokenAuth::new(&config.token_file));
    let mut oauth = None;
    if config.oauth.enabled {
        match OAuthServer::new(&config.oauth) {
            Ok(server) => {
                let problems = server.problems();
                for problem in &problems {
                    warn(&format!("OAuth: {problem}"));
                }
                if check_config && !problems.is_empty() {
                    return Err("OAuth configuration check failed".into());
                }
                oauth = Some(Arc::new(server));
            }
            Err(error) => {
                let message = format!("OAuth disabled: cannot open state database: {error}");
                if check_config {
                    return Err(message);
                }
                warn(&message);
            }
        }
    }
    let auth: Arc<dyn Authenticator> = match &oauth {
        Some(server) => Arc::new(DualAuth {
            static_auth,
            oauth: Some(server.clone()),
        }),
        None => static_auth,
    };
    let rate = &config.rate_limit;
    let limiter = Arc::new(FailureLimiter::new(
        rate.failures,
        rate.window_seconds,
        rate.lockout_seconds,
        rate.global_failures_per_minute,
    ));
    let backend = match query_client {
        Some(client) => assemble_backend_with(client),
        None => assemble_backend(
            config.dsn.clone(),
            config.statement_timeout_ms,
            config.dsn_password_file.clone(),
        ),
    }
    .map_err(|error| error.to_string())?;
    let mut app = McpApp::new(config, auth, backend, limiter);
    app.presence = presence;
    app.oauth = oauth;
    if let Some(error) = app.auth.error() {
        let message = format!("token file problem: {error}");
        if check_config {
            return Err(message);
        }
        warn(&message);
    }
    Ok(Arc::new(app))
}

#[cfg(test)]
#[path = "tests/gateway.rs"]
mod tests;
