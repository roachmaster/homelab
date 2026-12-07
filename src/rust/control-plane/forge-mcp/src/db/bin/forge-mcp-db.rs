//! Entry point for `forge-mcp-db`.

#[path = "../commands/forge-mcp-db.rs"]
mod command;

fn main() {
    command::run()
}
