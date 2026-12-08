//! Entry point for `forge-mcp-host`.

#[path = "../commands/forge-mcp-host.rs"]
mod command;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    command::run()
}
