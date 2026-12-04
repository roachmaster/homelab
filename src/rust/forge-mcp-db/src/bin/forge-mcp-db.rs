//! The Homelab MCP server binary (mcp_server.py's main):
//! --config PATH [--check-config]. Static tokens keep working
//! when the OAuth state database cannot be opened.

use std::path::PathBuf;
use std::sync::Arc;

use forge_mcp_db::app::{Authenticator, McpApp};
use forge_mcp_db::auth::{BearerTokenAuth, FailureLimiter};
use forge_mcp_db::boot::assemble_backend;
use forge_mcp_db::config::load_config;
use forge_mcp_db::oauth::{DualAuth, OAuthServer};
use forge_mcp_db::presence::create_provider;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<String> = None;
    let mut check_config = false;
    let mut admin_socket = None;
    let mut index = 0;
    while index < argv.len() {
        match argv[index].as_str() {
            "--config" => {
                config_path = argv.get(index + 1).cloned();
                index += 2;
            }
            "--credential-admin-socket" => {
                let Some(path) = argv.get(index + 1) else {
                    eprintln!("--credential-admin-socket requires a path");
                    std::process::exit(2);
                };
                admin_socket = Some(PathBuf::from(path));
                index += 2;
            }
            "--check-config" => {
                check_config = true;
                index += 1;
            }
            other => {
                eprintln!("unrecognized argument: {other}");
                std::process::exit(2);
            }
        }
    }
    let Some(config_path) = config_path else {
        eprintln!("--config is required");
        std::process::exit(2);
    };
    let config = match load_config(&config_path) {
        Ok(config) => Arc::new(config),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    if let Some(socket) = admin_socket {
        if check_config {
            eprintln!("--check-config applies to the public MCP service");
            std::process::exit(2);
        }
        use forge_mcp_db::credential_store::{CredentialStore, DEFAULT_GROUP};
        let store = CredentialStore::new(PathBuf::from(&config.token_file), DEFAULT_GROUP.into());
        if let Err(error) = forge_mcp_db::credential_admin::serve(&socket, store) {
            eprintln!("credential admin socket: {error}");
            std::process::exit(1);
        }
        return;
    }
    // build_app()
    let presence = match create_provider(&config.presence) {
        Ok(presence) => presence.map(Arc::new),
        Err(error) => {
            eprintln!("presence unavailable: {error}");
            std::process::exit(2);
        }
    };
    let static_auth = Arc::new(BearerTokenAuth::new(&config.token_file));
    let mut oauth = None;
    if config.oauth.enabled {
        match OAuthServer::new(&config.oauth) {
            Ok(server) => {
                let server = Arc::new(server);
                let problems = server.problems();
                for problem in &problems {
                    eprintln!("OAuth: {problem}");
                }
                if check_config && !problems.is_empty() {
                    std::process::exit(2);
                }
                oauth = Some(server);
            }
            Err(error) => {
                eprintln!("OAuth disabled: cannot open state database: {error}");
                if check_config {
                    std::process::exit(2);
                }
            }
        }
    }
    let auth: Arc<dyn Authenticator> = match &oauth {
        Some(server) => Arc::new(DualAuth {
            static_auth: static_auth.clone(),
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
    let backend = assemble_backend(
        config.dsn.clone(),
        config.statement_timeout_ms,
        config.dsn_password_file.clone(),
    )
    .unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(2);
    });
    let mut app = McpApp::new(config.clone(), auth, backend, limiter);
    app.presence = presence;
    app.oauth = oauth;
    let app = Arc::new(app);
    if let Some(error) = app.auth.error() {
        eprintln!("token file problem: {error}");
        if check_config {
            std::process::exit(2);
        }
    }
    if check_config {
        println!("config ok");
        return;
    }
    let listener =
        match std::net::TcpListener::bind((config.listen_host.as_str(), config.listen_port)) {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!(
                    "cannot bind {}:{}: {error}",
                    config.listen_host, config.listen_port
                );
                std::process::exit(1);
            }
        };
    if let Ok(address) = listener.local_addr() {
        eprintln!("listening on {address}");
    }
    forge_mcp_db::http::serve(listener, app);
}
