//! Entry point for `forge-mcp-oauth`.

#[path = "../commands/forge-mcp-oauth.rs"]
mod command;

fn main() {
    command::run()
}
