# `forge-web-host`

Reusable, single-user, loopback-only HTTP/1.1 web-host infrastructure for Forge
UI applications.

This crate is IDE-, game-, studio-, remote-TLS-, and database-free. It preserves
workspace-wide `unsafe_code = "forbid"` and depends only on `ui/`-boundary
contracts (`forge-clients` for Cloudflare Access verification and rooted-FS
`FsOps` asset reads, `forge-core` for `Factory`, ingress, and `Bridge`
contracts, `httparse` for bounded HTTP/1.1 request-head parsing,
`serde`/`serde_json` for typed configuration, dispatch envelopes, and manifest
values, `sha2` for manifest digest verification, `getrandom` for 256-bit
session tokens, and `subtle` for constant-time token verification).

## Modules

- `assets`: Manifest-verified static asset loading and HTTP/1.1 serving
  (`Assets`, `AssetFactory`, `AssetReader`, `RootedFsReader`, `BundleSpec`,
  `AssetError`, `matches_digest`, `UI_ASSET_NAMES`, and default version/limit
  constants) expressed over `forge-clients::fs` (`FsOps` + `FsConfig::with_root`)
  with a pluggable `AssetReader` seam for downstream capability adapters.
- `dispatch`: Reusable `/forge/v1/dispatch` protocol parsing, admission helpers,
  and single-owner typed bridge (`Bridge<P, E>`, `BridgeBuilder<P, E>`,
  `DispatchBuildError`, `DispatchConfig`, `DispatchHead`, `DispatchContext`,
  `DispatchReply<E>`, `parse_dispatch_head`, `admit_session_destination`,
  `admit_with`, `map_dispatch_error`, and canonical header/route constants).
- `http`: Bounded synchronous HTTP/1.1 wire framing (`Request`, `Incoming`,
  `Response`, `Rejection`, `LimitedBytes`, `read_head`, `complete_request`,
  `write_response`, `write_response_with_csp`, `browser_admitted`,
  `status_reason`), single-step accept (`serve_next`), and the multi-reader /
  single-owner loopback worker pool (`serve`, `ServerConfig`, `RouteDecision`,
  `ServeOutcome`, `ServeError`, `refuse_expired`).
- `session`: Reusable single-operator CSP/CSRF browser session machinery
  (`Session<B>`, `SessionAuth`, `SessionConfig`, `SessionError`,
  `ResumeOutcome`, `random_token`, `constant_time_token_eq`, `validate_csp`,
  `https_authority`, and default cookie/CSRF/CSP constants).
