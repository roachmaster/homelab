# forge-mcp

The default library exposes the transport-independent Mission Control API. The
tool registry, request and response types, and boot registrar are available
under their existing `forge_mcp` paths.

| Cargo feature | Rust module | Binary targets |
| --- | --- | --- |
| `db` | `forge_mcp::db` | `forge-mcp-db`, `forge-mcp-tokens`, `forge-mcp-oauth` |
| `host` | `forge_mcp::host` | `forge-mcp-host` |

The protected MCP release selects the `db` feature and `forge-mcp-db` binary.
The transport host supports stdio and HTTP. Its backend selection and the
remaining Mission Control design are described in [DESIGN.md](DESIGN.md).
