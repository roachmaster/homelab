# Interfaces workspace

The interfaces set exposes Forge capabilities through a synchronous local
terminal application and Mission Control MCP contracts and transports.
It owns command presentation and boundary translation, not the durable
work lifecycle or general-purpose service discovery.

Source baseline: [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
Reviewed manifests, public exports and selected implementations.

## Packages and features

| Package | Responsibility | Normal Forge dependencies |
| --- | --- | --- |
| [forge-local](forge-local/src/lib.rs) | Local command composition, terminal parsing and volatile jobs | forge-core, forge-macros, forge-clients; optional forge-jobs |
| [forge-mcp](forge-mcp/src/lib.rs) | MCP contracts, database gateway and transport host | forge-core; optional forge-clients, forge-macros, forge-postgres |

forge-local defaults to disk and jobs. disk enables the disk client;
jobs enables the volatile local engine; durable-jobs selects the separate
runtime forge-jobs capability and Unix supervision dependencies.

forge-mcp defaults to the portable contract and registrar. db enables the
database gateway, OAuth and credential tools; host enables the MCP
stdio/HTTP server. These features are independent. test-doubles forwards
the PostgreSQL double feature when selected; test-support includes db and
PostgreSQL test support. See [local manifest](forge-local/Cargo.toml) and
[MCP manifest](forge-mcp/Cargo.toml).

## forge-local

| Public API | Responsibility |
| --- | --- |
| Application, LocalConfig, BootstrapError | Explicit local composition |
| Command, CommandKind, CommandInfo, Output, RunError, AppError | Finite command and result contracts |
| ArgumentDescriptor, CommandDescriptor, DescribeCommand, DataType, Presence, DescriptorError | Shared command metadata |
| NodeCommand, NodeConfig, NodeRequest, NodeResponse, NodeInfo, NodeStatus, NodeState | Node capability contracts |
| DiskCommand, DiskResponse, DirectoryListing, PermissionInspection | Feature-selected disk contracts |
| terminal::console, parser, help, run, format_output | Local presentation and checked dispatch |
| jobs | Optional volatile job capability |

[Application](forge-local/src/application.rs) owns the frozen bridge,
context and request counter. LocalConfig defaults node_id to local and
has an optional disk directory when disk is enabled. bootstrap selects
the normal client facade; bootstrap_with_node_registrar permits a trusted
replacement typed node registrar. A replacement is not sandboxed.

[Command](forge-local/src/application/command.rs) is a finite payload sum:
Commands (discovery), Node, optional Jobs and optional Disk. CommandKind
is generated from schema-validated template inputs. CommandInfo couples
route, kind and descriptor at successful registration; it is presentation
metadata, not a permission or service lookup key. Output mirrors the
selected capability. Discovery itself passes through checked dispatch.

[Terminal](forge-local/src/terminal/mod.rs) translates registered metadata
into typed commands and presents outputs. It does not perform shell
execution, remote transport or arbitrary client lookup.

### Local trust boundary

LocalAdmission returns success unconditionally. The process operates under
its OS credentials. This is not authentication, per-user authorization,
filesystem confinement or a remote access boundary. A remote host must
not reuse this admission policy as a security policy.

### Two different job capabilities

[Local jobs](forge-local/src/jobs/mod.rs) exports JobsHandle, JobsFactory,
JobsFactories, register/register_with and contract/program types. The
local command sum supports submit, inspect, list, step and cancel.
These jobs are bounded, volatile and manually stepped. LocalPrincipal
is trusted in-process selection, not authenticated identity.

Active intent keys do not expire; terminal results and intents expire
together on later calls. No unexpired record is evicted to admit work.
There is no background progress, preemption, restart recovery or durable
acceptance. Blocking terminal reads pause the owner pump. Trusted callback
panics poison the handle rather than roll back state.

The durable-jobs binary instead selects the independent runtime
forge-jobs capability, documented in [runtime](../runtime/README.md).
Do not equate volatile local receipts with durable job or coding-task receipts.

## forge-mcp: portable contract

[contract](forge-mcp/src/api/contract/mod.rs) exposes McRequest, McResponse,
McError, MissionControlPort, WorkSubmit, Decide, DrivePacketNotify,
DrivePacketKind, DrivePacketReceipt, WorkView, WorkflowView, EventView,
ToolDescriptor, TOOLS, tool_descriptor, parse_tool_call, response_to_json
and TASK_AUTHORING_PROMPT.

[MissionControlPort](forge-mcp/src/api/contract/port.rs) is Send + Sync and
returns a Send future from execute(McRequest). This async consumer contract
is distinct from the synchronous IoClient seam in boot. The portable
library does not require a production network or SQL adapter.

[boot](forge-mcp/src/api/boot/mod.rs) exports Config, BootError, ClientFactory,
Factories, register_with, MissionControlRequest/Response/Error and
MISSION_CONTROL_BINDING. A memory FakePort is available in tests or with
test-doubles.

### Static tool inventory

The [registry](forge-mcp/src/api/contract/registry.rs) declares seven tools.
These descriptors are not authorization grants or the complete inventory
of the separate database gateway.

| Tool | Read-only | Destructive annotation |
| --- | --- | --- |
| forge.work_get | yes | no |
| forge.workflow_get | yes | no |
| forge.events_list | yes | no |
| forge.work_submit | no | no |
| forge.work_cancel | no | yes |
| forge.decide | no | yes |
| forge_drive_packet_notify | no | no |

[Request contracts](forge-mcp/src/api/contract/request.rs) define one
McRequest variant per operation. WorkSubmit carries project alias,
base revision, agent profile, prompt, acceptance criteria, idempotency
key and workflow policy digest. Its dispatch body fixes mode to plan
and includes the supplied request ID. The destination is ide.work.submit.
The schema requires a 40-hex base revision, 64-hex policy digest,
nonempty prompt/criteria and a 1–128 character idempotency key.
Schema declarations alone do not prove server-side validation.

DrivePacketNotify maps to drive.packet.notify. DrivePacketKind distinguishes
Plan, CandidateTest and PullRequest; the latter two require a code target.
Notification of a staged packet is not proof that it was executed.

## forge-mcp database gateway (db feature)

[db](forge-mcp/src/db/mod.rs) contains app, auth, backend, boot, config,
http, oauth, presence, sql_guard, task_read and credential administration
modules. It exposes SubmitClient, SubmitRequest, SubmitResponse and
SubmitTransportError for task submission. The gateway combines read-only
PostgreSQL access with separate task-control/submit dispatch paths;
read-only SQL does not mean the entire MCP surface is read-only.

[db boot](forge-mcp/src/db/boot/mod.rs) exports assemble_gateway,
assemble_backend, assemble_backend_with, register/register_with,
BackendFactory, AuthFactory, OAuthFactory, TaskReadFactory/Recipe,
SqlBackendClient, FileTokenStore, SqliteOAuthClient and typed SQL/token/OAuth
request and response contracts. The HTTP listener remains in the binary.

### Read-only database boundary

[sql_guard](forge-mcp/src/db/sql_guard.rs) declares a 20,000-character
query bound and checks for a single read-only statement, rejecting obvious
mutation and disallowed functions. The guard is defense in depth, not
the security boundary. The documented boundary is a SELECT-only role,
READ ONLY transaction always rolled back, and statement timeout.
Database grants and actual transaction behavior require separate evidence.

[task_read](forge-mcp/src/db/task_read.rs) exposes TaskRead, TaskSection,
TaskReadClient, TaskReader, TaskReaderFactory and dispatch.
TaskRead parses a UUID and one of three closed sections:

| Section | Fields |
| --- | --- |
| Brief (default) | title, status, mode, agent_profile |
| Assignment | prompt, acceptance_criteria |
| Metadata | project_alias, base_revision, workflow_id, task_kind, revision |

The parser accepts id and section only, despite an error message mentioning
view. Registration and creation perform no I/O. dispatch validates before
calling the selected client; the backend uses a parameterized UUID and
fixed section projection. The singleton shares the selected client without
implicit retry, background work or global lookup.

Authentication, OAuth, token administration and connection presence are
separate modules. Credential custody and deployment-specific grants belong
to the configured host, not to the portable contract.

## forge-mcp transport host (host feature)

[host](forge-mcp/src/host/mod.rs) exports Backend, FakePort, LivePort,
fake/live selection, ReadClient, ReadFuture, ReadRequest, McpServer,
input_schema and rmcp::ServerHandler. The server handler is transport-neutral;
the executable supplies stdio or HTTP hosting.

[host boot](forge-mcp/src/host/boot/mod.rs) exports assemble,
assemble_with_reads, register/register_with, Config, BootError,
LiveIoClient, LiveClientFactory, InjectedClientFactory, ServerFactory,
ServerRecipe and factory groups. ServerRecipe requires the portable
Mission Control binding; assembly uses Registry and Singleton.
The live and fake backends must preserve the same typed contract, but
fake execution is not evidence of real authentication or durable writes.

## Integration flow

Local terminal: descriptor-driven parsing -> typed command -> frozen
header-selected bridge -> selected client -> typed output -> presentation.

MCP: transport and host authentication -> tool/schema decoding -> typed
McRequest -> selected backend -> read-only database operation or separately
admitted runner dispatch -> McResponse -> protocol encoding.

The MCP layer translates rather than redesigns work contracts. Runtime
admission, expected revisions, idempotency and policy checks remain the
responsibility of the selected downstream capability.

## Executables

| Package | Binary | Required feature |
| --- | --- | --- |
| forge-local | forge | none |
| forge-local | forge-jobs | durable-jobs |
| forge-mcp | forge-mcp-db | db |
| forge-mcp | forge-mcp-oauth | db |
| forge-mcp | forge-mcp-tokens | db |
| forge-mcp | forge-mcp-host | host |

## Verification

From the repository root:

```bash
cargo test --manifest-path src/rust/interfaces/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/interfaces/Cargo.toml --locked -p forge-local --features durable-jobs
cargo test --manifest-path src/rust/interfaces/Cargo.toml --locked -p forge-mcp --features db,test-doubles --test task_read_component --test offline_http_and_admin --test offline_cli_oauth_and_http
cargo test --manifest-path src/rust/interfaces/Cargo.toml --locked -p forge-mcp --features host,test-doubles --test offline_cli_and_boot
```

Durable local job supervision requires its supported Unix environment.
The named MCP targets are declared in its manifest. Real database grants,
OAuth journeys, transport authentication and runner dispatch require
matching integration evidence. These commands are verification entry
points, not executed test receipts.
