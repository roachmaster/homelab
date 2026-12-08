# Forge agent: configured node and project inspection

**Implemented configured service — reviewed 18 November 2026.** The synchronous
agent serves typed node information, project inspection and digest-verified source
reads. Unix managed-project writes are a separate opt-in capability: the project
must enable `managed_writes`, the verified peer needs both read and write grants,
and an unprivileged dedicated UID must own its private workspace. The ordinary
project catalog stays read-only when those conditions are absent.

The CLI exposes node-info and inspection commands; the web host uses the source
and managed-write client contracts. The server can explicitly bind a non-loopback
address, while automated process fixtures use localhost and temporary credentials.
Repository support and those fixtures do not certify a particular physical-host
deployment, trust provisioning or firewall setup; see the
[operational inventory](../../../../docs/architecture/forge-ide-system-inventory.yaml).
The agent supplies no shell, arbitrary process runner or remote job manager.

## Fixture benchmark

The optional `driver` feature exposes `forge_agent::driver` and the
`forge-agent-driver` binary on Unix. The default `forge-agent` role uses
the source-agent dependencies. Enabling the benchmark adds the process
client, YAML parser and Unix driver dependency to the package. The benchmark
keeps its own CLI, account checks and boot registrar.
[Driver guide](src/driver/README.md)

## Run

From the repository root (dependencies fetched as in the workspace README):

```bash
make agent                            # help: no config/project/network access
make agent ARGS='serve --config /path/to/server.json'
make agent ARGS='node.info --config /path/to/client.json --node lab'
make agent ARGS='inspect --config /path/to/client.json --node lab --project workspace'
# Or after cargo build --manifest-path src/rust/authoring/Cargo.toml -p forge-agent:
"${CARGO_TARGET_DIR:-src/rust/authoring/target}"/debug/forge-agent --help
```

Cargo/Make diagnostics go to stderr. Client success writes one complete YAML
report to stdout; errors are nonzero with no partial report generated. A failing
stdout can still accept a prefix before returning an OS write error; output is
not a transactional file write. Duplicate/unknown options and malformed aliases
are rejected. `inspect` maps to the canonical `ide.inspect@1` operation.
`node.info` returns configured node identity and compiled OS/architecture, not a
health probe or hardware inventory. Reports preserve the existing IDE semantics,
including `complete: false`; successful transport does not imply complete inspection.

## Explicit startup configuration

JSON is a **startup boundary format**, deserialized into typed configuration;
internal requests/results remain typed enums and structs. No environment search,
URL guessing or service-locator lookup. Paths below are illustrative; supply your
own already-provisioned certificates. The program never generates credentials,
installs trust roots, edits permissions or deploys a host. DER files contain an
X.509 chain, PKCS#8 private key and trusted CA roots. Protect key/config files with
host permissions. Relative file and project paths resolve against the config
file's parent, not a remote request. Project roots cannot contain `..`.

Server:

```json
{
  "mode": "server", "bind": "127.0.0.1:9443", "allow_non_loopback": false,
  "node": "lab-node", "incarnation": "run-2026-11-02",
  "credentials": {"chain": ["server.der"], "key": "server.key.der", "roots": ["ca.der"]},
  "peers": [{"certificate": "reader.der", "subject": "developer", "node_info": true, "projects": ["workspace"]}],
  "projects": [{"alias": "workspace", "root": "/absolute/trusted/project"}],
  "limits": {"request_bytes": 4096, "response_bytes": 4194304, "timeout_ms": 5000, "poll_ms": 100}
}
```

Client:

```json
{
  "mode": "client",
  "credentials": {"chain": ["reader.der"], "key": "reader.key.der", "roots": ["ca.der"]},
  "nodes": [{"name": "lab", "address": "127.0.0.1:9443", "server_name": "localhost", "node": "lab-node", "incarnation": "run-2026-11-02"}],
  "limits": {"request_bytes": 4096, "response_bytes": 4194304, "timeout_ms": 5000, "poll_ms": 100}
}
```

`server_name` must match the server certificate; the socket address is configured
separately. Choose a fresh incarnation for a replacement host. TLS verifies the
certificate chain/name; the exact verified peer leaf must also match a configured
subject. Subject allowlisting is **not** operation authorization. Each subject
separately receives `node_info` and an explicit set of project aliases. No peer
header can grant identity. Unknown and forbidden aliases both return forbidden,
without revealing root/existence. The caller cannot supply a root or expand limits.
An empty project list supports node-only serving with the same registry type.

## Public composition and dependency direction

- [`forge_ide::assembly::register_projects`](../../ide/forge-ide/src/boot/registration.rs) validates
  a whole runtime-length alias catalog and stages **one `ProjectFactories` group**.
  It does not loop a type-growing `Registry<G>` at runtime, read roots or construct
  instances. `register_ide` is unchanged for individual consumers.
- [`host`](src/boot/host/server.rs) registers node, project, Unix managed writer, and gateway
  factory groups in one registry. After freeze, it constructs instances, retains
  each writable project's writer in a `Singleton`, and wires policy and bridge
  routes before publishing the listener. A startup failure drops previously
  created handles without publishing `READY`. Startup config and certificate
  reads happen at the configuration boundary. Configured roots and managed
  journals open during factory creation.
- [`command`](src/dispatch/command.rs) owns the finite `AgentCommand`/reply sums. Verified
  transport context feeds the [`dispatch`](src/dispatch/service.rs) bridge. Target, expiry, header route/version,
  operation permission and payload kind are checked. Project read checks precede
  inspection/source effects. Managed writes additionally require both configured
  project grants; their owner key is namespaced by the verified transport subject
  before invoking the retained writer.
- [`forge_ide::remote`](../../ide/forge-ide/src/task/remote/mod.rs) owns the optional typed
  `RemoteIdeClient`, `RemoteInspectTask`, `InspectCall`, `InspectReply` and report
  validator. The task prepares a typed call and validates the response. It receives
  no endpoint/config-file lookup or wire JSON. `Task` itself is unchanged.
- [`forge_remote_https::gateway`](../../ide/forge-remote-https/src/gateway.rs) owns generic
  `GatewayCodec`, bounded serving and an externally unconstructible
  `VerifiedContext`. Its optional [`ide`](../../ide/forge-remote-https/src/ide.rs) module
  owns private report DTOs and `HttpsIdeClient`, selected via a public registrar.
  The adapter imports capability contracts, never the application.
- The CLI's own commands/help use a [local bridge](src/boot/host/local.rs) binding; local admission is not
  network authentication. Output uses a narrow `IoClient<Vec<u8>>`. All remote
  calls still pass destination authorization. The local IDE CLI stays local.

Default IDE consumers omit remote/YAML/HTTPS; default HTTPS consumers omit the
IDE/parser. Only this application selects both. Public consumer fixtures import
real capability exports; no example-private registrar or `include!` workaround.
No core package acquires Tokio, TLS, JSON, parser or application dependencies.

## One authenticated front door

Both calls are **POST `/forge/v1/dispatch`**. Header destination chooses the
registered operation, not a URL/controller per task. Existing bounded singleton
`Forge-*` headers carry target/incarnation, contract version, request/correlation
IDs and absolute expiry. They cannot override TLS identity. Strict payload DTOs
cover `node.info`, `ide.inspect`, `ide.source` and `ide.managed_write` with
validated project aliases where required. Header/payload/version mismatch and
unknown fields reject before effects. Unsupported methods return
405 with `Allow: POST`; GET/PUT/PATCH/DELETE are not implemented.

This is a command gateway over HTTPS, not resource-oriented REST. See the
[wire contract](../../ide/forge-remote-https/README.md) and
[single-front-door skill](../../../../.agents/skills/design-forge-front-door/SKILL.md).

## Bounds and lifecycle

| Bound | Current policy |
| --- | --- |
| Startup JSON / DER file | 1 MiB / 16 KiB each; 1..8 chain/root files |
| Catalog | 0..128 projects; 1..32 subjects; 1..128 named client nodes |
| Gateway request / response | default 4 KiB / 4 MiB; configurable hard caps 64 KiB / 16 MiB |
| Connection / accept polling | default 5 s / 100 ms; maximum 30 s / 1 s |
| Serving | one synchronous owner, one accepted connection/request at a time; no task queue or per-request thread |
| Report acceptance | bounded tree/declaration/string/source-byte counts; [exact defaults](../../ide/forge-ide/src/task/remote/mod.rs) |
| Source inspection | existing [IDE traversal/parser limits](../../ide/forge-ide/README.md), `.git`/`target` excluded |

For the IDE client, `response_bytes` caps the received report independently of
`request_bytes`. The preserved node-only client uses its legacy symmetric
`max_body_bytes=request_bytes` cap for request and response (default 4 KiB);
`response_bytes` does not change that node-client limit. Server gateway
`response_bytes` caps both operation responses.

`READY address` is emitted only after assembly/listen succeeds. SIGINT/SIGTERM
(and supported SIGHUP via `ctrlc` termination handling) set a stop flag. Admission
rechecks it immediately before dispatch. Idle accept polling permits stop without
a request. Already-admitted synchronous native I/O/parser work may finish late;
there is **no hard shutdown grace bound or forced cancellation**. `STOP REQUESTED`
is best-effort acknowledgement, not proof the active callback ended. `STOPPED`
marks the return path which releases the owned listener/runtime. Optional
`--max-connections N` is a bounded test/demo lifecycle; rejected accepted
connections count, idle polls do not. A slow peer can occupy this one-owner server;
there is no availability guarantee or production rate limiter.

Construct, use **and drop** the HTTPS objects on their synchronous owner, not inside
an unrelated async runtime. The private Tokio runtime does not make the bridge or
capability tasks Send/Sync. `ctrlc` owns one process signal thread, not a request
executor. [Signal library contract](https://docs.rs/ctrlc/3.5.2/ctrlc/).

Original expiry/deadline is preserved across network read, decode and validation;
post-operation checks can report late completion, not interrupt work. A timeout
may mean inspection executed; no automatic retry, exactly-once guarantee, durable
acceptance or resume checkpoint. Bounded byte buffers prevent unbounded transport
output, not exact process-memory accounting. The independent 96-container wire-depth cap can reject a report within individual
tree/syntax-depth limits. Source inspection and report decode
are synchronous trusted-project work, not hostile-source sandboxes. Reports can
expose names, type spellings and diagnostics; they are not secret-redacted or an
atomic filesystem snapshot. Mutation is limited to explicitly enabled managed
projects under the separate write contract; shell execution and caller-selected
absolute roots are not exposed.

## Verification and next boundary

`make ci` includes actual binary tests spawning server/client children on localhost,
with temporary CA/leaf credentials and owned source fixtures. Cases include a
byte-for-byte local/remote YAML comparison, wrong server/client identities,
operation/project denial, target/incarnation mismatch, unknown node, unavailable
or stalled peer, response limits, invalid catalog, rejected-request continuity,
max-connection exit and signal-driven listener release. Direct tests count zero
capability calls after admission/variant/resource rejection. No private keys are
committed. This demonstrates two processes, **not two physical machines**.

A real two-host trial still needs explicitly authorized credential distribution,
network exposure and host controls. Remote jobs, delegation, process
launch, additional HTTP methods and alternate carriers remain later decisions.

## Read-only source operation

The same authenticated gateway now admits `ide.source@1` independently by operation
and project grant. Project configuration creates source tasks from the registered
inspection factories after freeze. No browser-supplied absolute root is accepted:
the request names one configured alias, relative native components and an expected
SHA-256. Source reads preserve no-follow/exclusion policy and the fixed 1 MiB text
limit. Changed bytes fail and require inspection again. This operation uses the
existing project read grant; it adds no write, terminal or execution capability.
Deploy the updated agent and IDE host/codec together for the report digest schema.

## Managed inline writes

The Unix agent can opt a project into `ide.managed_write@1` with
`"managed_writes": true` on the project and `"write_projects": ["project-alias"]`
on the admitted peer. The peer must also have the existing read grant. The agent
must run under an unprivileged dedicated UID that owns the private `0700`
workspace. Use a workspace whose writers are all fenced through the managed
writer. The journal and target must be on the same filesystem.

The browser host exposes `ide.edit_write` for guarded Apply, Undo, bounded direct
Save and status checks. Its native write service maps that application operation
to the agent's `ide.managed_write`; these are distinct layers, not two public URLs.
The host retains staged proposal content and binds direct saves to verified source
and operation identity. The agent verifies the file digest and physical identity before
publishing the staged replacement and recording its receipt. Undo rechecks the
published revision and is available for 30 minutes. The private journal has a
32-receipt cap and reserves its last slot for Undo. Reaching the cap blocks new
operations until the workspace is taken offline and its journal is archived.


## Implementation and evidence map

- [Configuration](src/boot/config.rs) validates the project/peer write-grant agreement.
- [Host assembly](src/boot/host/server.rs) stages managed-writer recipes with node, project and
  gateway groups, freezes, then creates and retains per-project writers.
- [Command sums](src/dispatch/command.rs) and [dispatch](src/dispatch/service.rs) own typed
  request/reply sums and independent route/project checks; focused tests reject a write
  missing either grant.
- [Managed writer](../../ide/forge-ide/src/io_client/strategies/managed_write.rs) owns no-follow
  paths, revision fences, durable receipts, recovery and Undo limits.
- [Process fixtures](tests/process.rs) cover the configured read path and startup/
  shutdown behavior; they do not by themselves establish every managed-write
  filesystem invariant or a live cross-host deployment.

The [original remote-IDE proposal](../../../../docs/proposals/remote-ide.md)
is a dated design record. Use this guide and source for the implemented scope.
