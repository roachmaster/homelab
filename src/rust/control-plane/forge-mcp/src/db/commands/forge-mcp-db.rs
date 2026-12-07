//! The Homelab MCP server binary (mcp_server.py's main):
//! --config PATH [--check-config]. Static tokens keep working
//! when the OAuth state database cannot be opened.

use std::path::PathBuf;
use std::sync::Arc;

use forge_mcp::db::boot::assemble_gateway;
use forge_mcp::db::config::load_config;

pub(super) fn run() {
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
    let config = match load_config(&config_path).and_then(|mut config| {
        config.access = forge_clients::access::AccessVerifier::for_role()
            .map_err(|e| forge_mcp::db::config::ConfigError(e.into()))?;
        Ok(config)
    }) {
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
        use forge_mcp::db::credential_store::{CredentialStore, DEFAULT_GROUP};
        let store = CredentialStore::new(PathBuf::from(&config.token_file), DEFAULT_GROUP.into());
        if let Err(error) = forge_mcp::db::credential_admin::serve(&socket, store) {
            eprintln!("credential admin socket: {error}");
            std::process::exit(1);
        }
        return;
    }
    let app = assemble_gateway(config.clone(), check_config, None, |message| {
        eprintln!("{message}")
    })
    .unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(2);
    });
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
    forge_mcp::db::http::serve(listener, app);
}
