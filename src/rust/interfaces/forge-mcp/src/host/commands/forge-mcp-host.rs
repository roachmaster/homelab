//! forge-mcp-host — thin binary entry point over `forge_mcp::host`.
//!
//! Typed config selects the backend implementation (fake by default — zero
//! external effects; live only when explicitly configured), validates the
//! selection before construction, and either opens stdio/Streamable HTTP or
//! executes one read-only `0090` telemetry view (`dora-metrics`, `toc-telemetry`).

use forge_core::provider::InstanceProvider;
use forge_mcp::host::cli::{parse_args, run_telemetry_command, HostAction};
use forge_mcp::host::{boot, Backend, FakePort, McpServer};

fn assemble_server() -> Result<McpServer, Box<dyn std::error::Error>> {
    let server = match std::env::var("FORGE_MCP_BACKEND").as_deref() {
        Ok("live") => {
            let token = match std::env::var("FORGE_MCP_TOKEN_FILE") {
                Ok(path) => Some(std::fs::read_to_string(&path)?.trim().to_owned()),
                Err(_) => None,
            };
            boot::assemble(boot::Config {
                pg_dsn: std::env::var("FORGE_MCP_PG_DSN").ok(),
                dispatch_url: std::env::var("FORGE_MCP_DISPATCH_URL")
                    .unwrap_or_else(|_| "http://127.0.0.1:18083/v1/dispatch".into()),
                token,
                require_mission_control: false,
            })?
            .acquire()?
            .clone()
        }
        _ => McpServer::new(Backend::Fake(FakePort)),
    };
    Ok(server)
}

#[tokio::main]
pub(super) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args)? {
        HostAction::Telemetry {
            request,
            dsn,
            backend,
            format,
        } => {
            let output = run_telemetry_command(request, dsn, backend, format).await?;
            println!("{output}");
        }
        HostAction::Serve { http_addr } => {
            let handler = assemble_server()?;
            match http_addr {
                Some(addr) => {
                    use rmcp::transport::streamable_http_server::{
                        session::local::LocalSessionManager, StreamableHttpService,
                    };
                    let service = StreamableHttpService::new(
                        move || Ok(handler.clone()),
                        std::sync::Arc::new(LocalSessionManager::default()),
                        Default::default(),
                    );
                    let router = axum::Router::new().nest_service("/mcp", service);
                    let listener = tokio::net::TcpListener::bind(&addr).await?;
                    eprintln!("forge-mcp serving Streamable HTTP on {addr}/mcp");
                    axum::serve(listener, router).await?;
                }
                None => {
                    use rmcp::ServiceExt;
                    eprintln!("forge-mcp serving stdio");
                    let service = handler.serve(rmcp::transport::stdio()).await?;
                    service.waiting().await?;
                }
            }
        }
    }
    Ok(())
}
