# `forge-web-host`

Reusable, single-user, loopback-only HTTP/1.1 web-host infrastructure for Forge
UI applications.

This crate is IDE-, game-, studio-, remote-TLS-, and database-free. It preserves
workspace-wide `unsafe_code = "forbid"` and depends only on `ui/`-boundary
contracts (`forge-clients` for Cloudflare Access verification and `httparse` for
bounded HTTP/1.1 request-head parsing; subsequent Wave 1A steps add session,
rooted-FS asset serving, and `/forge/v1/dispatch` bridge plumbing).

## Modules

- `http`: Bounded synchronous HTTP/1.1 wire framing (`Request`, `Incoming`,
  `Response`, `Rejection`, `LimitedBytes`, `read_head`, `complete_request`,
  `write_response`, `write_response_with_csp`, `browser_admitted`,
  `status_reason`), single-step accept (`serve_next`), and the multi-reader /
  single-owner loopback worker pool (`serve`, `ServerConfig`, `RouteDecision`,
  `ServeOutcome`, `ServeError`, `refuse_expired`).
