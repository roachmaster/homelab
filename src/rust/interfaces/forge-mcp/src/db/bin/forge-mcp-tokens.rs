//! Entry point for `forge-mcp-tokens`.

#[path = "../commands/forge-mcp-tokens.rs"]
mod command;

fn main() {
    command::run()
}
