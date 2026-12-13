# UI workspace

The UI set provides portable presentation contracts, browser/WASM integration,
and reusable native web-host infrastructure. Applications own their domain
state, commands, authorization policy and page composition. These crates
provide the mechanisms used to project that state and transport its effects.

Source baseline: [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
This overview is based on manifests, public entry points and selected
implementations; it is not an exhaustive audit of every generated adapter or
application consumer.

## Packages and dependencies

| Package | Responsibility | Normal Forge dependencies |
| --- | --- | --- |
| [forge-ui](forge-ui/src/lib.rs) | Portable typed presentation, framing, pagination and sanitized Markdown | forge-macros |
| [forge-ui-web](forge-ui-web/src/lib.rs) | WASM worker ABI and optional native asset generation | forge-ui; optional forge-core and forge-template |
| [forge-web-host](forge-web-host/src/lib.rs) | Native HTTP, asset loading, session lifecycle and typed dispatch | forge-core, forge-clients (cloudflare-access, fs) |

The browser adapter and native host are peers, not layers that import one
another. The application connects them through the generated asset and wire
contracts. See each package's Cargo.toml for external dependencies.
forge-ui-web has no default features; build-assets enables native generation
and its optional dependencies. forge-web-host enables test-doubles on its
forge-clients development dependency.

## Composition and execution

1. The application defines its typed model, event and effect types and projects
   state into a forge-ui view.
2. The application compiles its WASM worker and supplies those bytes, typed
   document, theme and transport declarations to forge-ui-web's asset factory.
3. The native application host loads the resulting bundle through forge-web-host
   and supplies its own session body, route handlers and admission policy.
4. Browser adapters exchange bounded JSON frames with the WASM model. The
   model returns presentation state and effects; transport declarations describe
   how requests and timers map back into model events.
5. The native host admits HTTP traffic, validates dispatch metadata and invokes
   registered application handlers. The returned event can drive another model
   transition.

The worker framing protocol version (1), WASM ABI version (model-specific),
asset manifest format (1), and HTTP contract version (1) are distinct
compatibility boundaries. The standard native asset loader expects ABI 19.

## forge-ui: portable presentation

| Module | Public API | Behavior |
| --- | --- | --- |
| [frame](forge-ui/src/frame.rs) | InputFrame, OutputFrame, RenderView, WasmModel, BoundedFrameWriter, FrameError, FailureKind | Typed model inputs, view/effect outputs and bounded serialization |
| [view](forge-ui/src/view.rs) | ViewModel, ViewModelBindings, Position, SourceSpan and typed bindings | Text, choices, buttons, inputs, checks, lists, tables, panes, source, transcript, badges, metrics, timelines and flow diagrams |
| [paging](forge-ui/src/paging.rs) | BoundedQuery, RowWindow, RowPage, page_rows, row_cost, included_ancestors | Local filtering, pagination and hierarchy projection |
| [markdown](forge-ui/src/markdown/render.rs) | render_markdown, render_markdown_file | Pure, bounded Markdown-to-HTML rendering |

ViewModel<A,F,C,R> lets consumers supply action, filter/input, context and
transcript role types. Its default is empty; set_text and set_visible update
an existing binding by ID or append one. ViewModelBindings exposes common
collections independently of the application type parameters.

InputFrame carries now_ms and a typed event. validate_clock rejects values
above the JavaScript safe integer maximum. OutputFrame carries protocol_version,
view, effects, error and has_workspace_work. Its constructors initialize the
protocol version and default workspace flag; with_error emits no effects.
The frame module declares an 8 MiB message cap, 4096-byte text bound and
256-byte filter bound. Consumers must actually apply the appropriate validators.
FailureKind distinguishes denied, unavailable, timeout, invalid response,
limit and cancellation. Timeout does not prove remote work stopped.

BoundedQuery uses literal case-sensitive substring matching. RowWindow keeps
offset and previous-page history; page_rows limits a page to 256 rows and
a conservative 192 KiB row budget. Row cost includes fixed overhead and escaped
text lengths; it is not an exact serialized size for arbitrary action payloads.
The final frame writer remains the output bound. included_ancestors assumes
a preorder hierarchy with parents preceding children.

Markdown escapes raw HTML and emits a fixed tag whitelist. Links and images
are restricted to HTTP(S) URLs; external image loading can still involve
browser network requests. The message renderer caps output at 32 KiB and
returns None for blank input or excess output. The file renderer accepts up to
64 KiB input, 128 KiB output and a 4 MiB inline lookahead work budget.
Neither reads files. Unsupported Markdown syntax is treated as literal text.

Example of portable view projection:

```rust
use forge_ui::ViewModel;

fn empty_view() -> ViewModel {
    ViewModel::default()
}
```

## forge-ui-web: worker and generated assets

[WasmWorkerCell](forge-ui-web/src/wasm.rs) owns a model and input/output buffers
behind RefCell. reserve_input validates length, clears previous input and
returns a WASM pointer integer into the owned buffer. dispatch_input decodes
typed JSON, calls dispatch_frame or error_output, and serializes through
BoundedFrameWriter. A failed serialization exposes no partial output; it
does not roll back a model transition. The caller must stop the instance
after ABI failure. output_ptr/output_len expose the output until release_output.
dispatch_bytes exercises the same decode/dispatch/encode path natively.
The export_wasm_worker! macro supplies the six-symbol worker ABI for a
consumer cdylib. Pointer integers are intended for WASM, not native pointer
dereferencing.

With build-assets enabled, the [generate module](forge-ui-web/src/generate/mod.rs)
exposes the following authoring and assembly surfaces:

| API | Responsibility |
| --- | --- |
| Document, Component, SiteRoute, PanePosition, TextStyle, ButtonEmphasis, ListDetailNavigation | Typed document and component declarations |
| Theme | Theme token representation |
| Transport, RequestBinding, HeaderBinding, RequestPolicy | Declarative effect-to-request mapping and response admission settings |
| TimerBinding, WorkspaceCheckpoint | Timer events and optional workspace checkpoint transport |
| AssetConfig, AssetFactory, AssetBundle, AssetError | Build input, construction, generated bytes and failures |
| register_assets, register_mounted_assets, MountOptions | Stage asset generation and optional same-origin subpath mounting |
| emit_html, render_mounted_shell | HTML emission and mounted shell generation |

[AssetConfig](forge-ui-web/src/generate/assets.rs) owns document, theme YAML,
transport and caller-provided WASM bytes. Registration stages a factory without
rendering, filesystem I/O or WASM execution. The factory does not compile WASM.
AssetBundle returns a file map and manifest bytes; the consumer owns publication.
MountOptions supports a validated same-origin asset prefix and optional
sessionStorage checkpoint key. render_mounted_shell emits the mounted shell
without compiling the WASM.

[Transport](forge-ui-web/src/generate/transport.rs) declares initial event,
request bindings, timers, optional workspace checkpoint endpoint and entry
actions. HeaderBinding selects literal values or fields. RequestBinding names
the effect kind, request ID, headers, CSRF setting, deadline/timeout and accepted
or error events. RequestPolicy describes delay, slot wait, session expiry
conditions, local checkpoint path and optional bare replies. TimerBinding
supersedes the previous timer of the same effect kind. Transport::minimal
constructs a transport without checkpointing, timers or entry actions.
These are declarations, not server authorization grants.

## forge-web-host: native serving and trust boundaries

| Module | Principal public APIs |
| --- | --- |
| [assets](forge-web-host/src/assets.rs) | AssetReader, RootedFsReader, AssetFactory, Assets, BundleSpec, matches_digest |
| [http](forge-web-host/src/http/mod.rs) | ServerConfig, serve, serve_next, RouteDecision, Request, Response, read_head, complete_request, write_response, Rejection |
| [session](forge-web-host/src/session/mod.rs) | Session, SessionConfig, SessionAuth, ResumeOutcome, random_token, constant_time_token_eq, validate_csp |
| [dispatch](forge-web-host/src/dispatch/mod.rs) | DispatchConfig, DispatchHead, DispatchContext, DispatchReply, BridgeBuilder, Bridge, parse_dispatch_head, admit_with |

### Static assets

The standard bundle contains index.html, style.css, main.js, worker.js and
app.wasm. The loader expects manifest format 1 and ABI 19, limits the manifest
to 16 KiB and each asset to 16 MiB, and verifies SHA-256 digests before serving
immutable in-memory bytes. A digest check is not a signature or proof of
publisher identity; the application must establish trusted manifest custody.

AssetReader is an injectable read-only port with a bounded read contract.
RootedFsReader uses forge-clients FsOps, checks path components and symlinks,
and reads bounded regular files. Alternate readers must preserve the same
contract.

### HTTP and ownership

The [server](forge-web-host/src/http/server.rs) is deliberately narrow:
loopback HTTP/1.1, no chunking, upgrades, keepalive or CORS. ServerConfig
receives a listener, authority, optional AccessVerifier, body limit, timeout
and CSP. serve_next handles at most one connection; serve classifies request
heads on reader threads. RouteDecision::Concurrent handles suitable requests
on readers; Serial hands work over a bounded channel to the single owner.
This lets static traffic be served without requiring every request to enter
the mutable application state owner. Expired work is refused before dispatch;
the refusal itself can receive a fresh write budget.

### Browser sessions

[Session](forge-web-host/src/session/state.rs) is memory-only and single-operator,
parameterized by application-owned body B. Pairing uses a one-use challenge;
trusted-proxy mode is configured by the operator, not asserted by a request
header. Session::new/new_at accept an explicit body; try_new variants allow
construction using the initial epoch. pair_at, authenticated_at and
authorized_at support explicit clock readings for tests.

Default pairing TTL is 5 minutes, session TTL 30 minutes, and pairing attempt
limit 20. Maximum TTLs are 10 minutes and one hour respectively. Tokens use
256 bits of OS randomness encoded as 64 lowercase hex characters. Default
cookie name is forge_ui, scoped to /forge/v1/dispatch, and the CSRF header is
forge-csrf. Cookie and CSRF checks are separate from trusted-proxy admission.
An active proxy session can be resumed without rotation; an expired session
rotates credentials and epoch and invokes the application rotation callback.
A second browser can share the same active operator session; this is not
multi-tenant session isolation.

### Typed dispatch

[Protocol](forge-web-host/src/dispatch/protocol.rs) defines the canonical
POST /forge/v1/dispatch path, envelope and contract version 1, exact Origin,
JSON content type, closed Forge header allowlist and target/expiry pairing.
DispatchConfig declares which destinations require target node, incarnation
and expiry metadata. DispatchHead extracts validated metadata; the host
constructs DispatchContext with verified session and proxy facts and deadline.

The built-in session destinations are ui.session.open and ui.session.resume.
Open is admitted outside trusted-proxy mode; resume requires an authenticated
session or trusted-proxy mode. admit_with additionally checks authenticated,
CSRF-verified application destinations against the supplied allow predicate.
The application still owns domain-specific authorization.

[BridgeBuilder](forge-web-host/src/dispatch/bridge.rs) registers exact routes
and expected typed payload kinds, then freezes the registry with the host's
admission closure. Bridge wraps forge-core's synchronous dispatch core.
DispatchReply carries protocol_version, event and optional csrf; cookie is
excluded from JSON and emitted as Set-Cookie. into_response enforces a
caller-supplied response bound. This transport does not itself implement
remote TLS, database operations or application business logic.

## Verification

From the repository root, use the peer manifest:

```bash
cargo test --manifest-path src/rust/ui/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/ui/Cargo.toml --locked -p forge-ui-web --features build-assets
cargo test --manifest-path src/rust/ui/Cargo.toml --locked -p forge-web-host
```

Review frame bounds and model projections in forge-ui, generated document and
transport tests under forge-ui-web/src/generate/tests, and session, dispatch
and HTTP tests in the corresponding forge-web-host modules. Application-level
browser journeys, actual WASM builds and installed proxy behavior require
separate verification. These commands are suggested verification entry points,
not a test execution receipt.
