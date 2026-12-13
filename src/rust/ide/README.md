# IDE workspace

The IDE workspace provides bounded project inspection, source retrieval,
typed remote node conversations and an optional mutual-TLS transport.
It is not the browser IDE, a compiler, or a deployed remote-agent service.
Application composition and operation grants belong to the consuming host.

Source baseline: [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
This overview covers manifests, public exports and selected implementation
paths; it does not certify every consumer or deployed configuration.

## Packages and dependency direction

| Package | Purpose | Forge dependencies |
| --- | --- | --- |
| [forge-ide](forge-ide/src/lib.rs) | Rooted project inspection, syntax summaries, AST graphs, revision-checked source reads and optional managed edits | forge-core; optional forge-remote and forge-macros |
| [forge-remote](forge-remote/src/lib.rs) | Transport-neutral addressed node-info calls and destination admission | forge-core |
| [forge-remote-https](forge-remote-https/src/lib.rs) | HTTPS/mTLS clients, servers and typed gateway codecs | forge-core, forge-remote; optional forge-ide |

All three packages have empty default feature sets. The remote contract does
not depend on the HTTPS implementation. JSON and Tokio transport machinery
belong to the HTTPS adapter, not the node-info contract.

## Feature selection

| Package / feature | Effect |
| --- | --- |
| forge-ide / remote | Enables remote inspection and source contracts |
| forge-ide / yaml | Enables YAML support and serde |
| forge-ide / write-contract | Enables typed managed-edit DTOs |
| forge-ide / managed-writes | Adds native managed-write implementation on Unix, with write-contract, nix and serde_json |
| forge-ide / cli | Enables YAML, serde_json and macro-generated CLI; required by the forge-ide binary |
| forge-remote-https / ide | Enables inspection and source codecs and forge-ide's remote feature |
| forge-remote-https / managed-writes | Enables IDE transport plus write-contract; does not itself enable the native writer |

See the [IDE manifest](forge-ide/Cargo.toml), [remote manifest](forge-remote/Cargo.toml)
and [HTTPS manifest](forge-remote-https/Cargo.toml).

## forge-ide: inspection and source capability

| Namespace | Public entry points |
| --- | --- |
| [boot](forge-ide/src/boot/mod.rs) | IdeConfig, AstGraphConfig, ProjectAlias, InspectFactory, AstGraphFactory, ProjectFactories, register_ide, register_ast_graph, register_projects |
| [io_client](forge-ide/src/io_client/mod.rs) | NativeFiles, FsRequest, FsResponse, FsEntry, EntryKind, FsError |
| [task](forge-ide/src/task/mod.rs) | InspectTask, InspectRequest, InspectError, Limits |
| [model](forge-ide/src/model.rs) | ProjectReport, TreeNode, Name, Entry, FileContent |
| [syntax](forge-ide/src/syntax/mod.rs) | analyze, SyntaxError, MAX_SOURCE_TOKENS and syntax model types |
| [ast_graph](forge-ide/src/ast_graph/mod.rs) | AstGraphRequest, AstGraphTask, analyze_file and graph model types |
| [source](forge-ide/src/task/source.rs) | SourceTask, SourceRequest, SourceDocument, SourceError, digest |
| [remote](forge-ide/src/task/remote/mod.rs) | InspectCall, InspectCommand, InspectKind, InspectReply, RemoteIdeClient, RemoteInspectTask, ReportLimits, validation helpers |
| [remote_source](forge-ide/src/task/remote_source/mod.rs) | SourceCall, SourceReply, SourceSelection, RemoteSourceTask, selection/reply validation |
| [managed_edit](forge-ide/src/managed_edit.rs) | ManagedRevision, WriteIntent, WriteRequest, WriteOutcome, WriteReceipt, ManagedCommand, ManagedResponse |

The crate aliases boot as assembly and io_client as filesystem. Registration
validates configuration without native I/O. The selected factory opens its
configured root after startup registration freezes. InspectRequest::Project
selects that root, rather than granting a filesystem path from request metadata.
The task receives a typed filesystem IoClient. Syntax analysis describes
declarations; it does not perform compiler type checking or macro expansion.

ProjectReport includes format version, completeness, entry/file counts,
bytes read and a tree. Consumers must not interpret an incomplete report as
proof that omitted entries do not exist.

### Inspection limits

[Limits](forge-ide/src/task/command.rs) validates positive values against hard
ceilings:

| Resource | Default | Maximum |
| --- | ---: | ---: |
| Entries | 10,000 | 100,000 |
| Tree depth | 32 | 64 |
| File bytes | 1 MiB | 4 MiB |
| Total bytes | 32 MiB | 256 MiB |
| Declarations per file | 20,000 | 100,000 |
| Syntax depth | 32 | 64 |

These are inspection bounds, not a wall-clock execution guarantee.

### Source retrieval

SourceTask takes a path and expected SHA-256 digest. It rejects empty paths,
non-normal components, excluded names and the write journal. It requests at
most 1 MiB through the injected filesystem port, checks the returned byte
length and digest, then rejects NUL-containing or non-UTF-8 content.
A changed digest returns SourceError::Changed rather than silently returning
newer source. The expected digest is revision evidence, not authorization.

RemoteSourceTask uses a typed selection with a project alias and accepted
report path, not an arbitrary URL. Remote inspection validation bounds an
already decoded report; wire-byte and decoder bounds belong to the adapter.
Reports can contain sensitive metadata and must remain within project grants.

### Managed edits

The default inspection surface is read-only. write-contract adds serializable
mutation contracts without filesystem effects. WriteIntent supports Apply
(proposal, path, expected revision, byte range and replacement) and Undo
(applied operation). WriteRequest carries owner, operation and expiry.
ManagedRevision retains device, inode and digest; only its digest accessor
is public. ManagedCommand supports BaseRevision, Execute and Status.
WriteOutcome distinguishes Applied, Reverted, Conflict and Unpublished.

On Unix with managed-writes, boot exports ManagedWriterConfig,
ManagedWriterFactory and register_managed_writers, and io_client exposes
the managed_write strategy. The host must supply authenticated ownership and
project authority. Merely decoding a WriteRequest or enabling the transport
feature does not grant permission to mutate a checkout.

## forge-remote: typed conversation and admission

| API | Responsibility |
| --- | --- |
| Target, valid_token | Validated node and incarnation identity; token bound 128 bytes |
| NodeCall, NodeCommand, NodeReply | Addressed typed request and response |
| RemoteNodeClient | Consumer-owned IoClient port for a prepared node call |
| ReadNodeInput, ReadNodeTask | Typed node-info acquisition |
| NodeInfo, NodeInfoSource, ReadNodeInfo | Node observation contract |
| Destination, Authorize | Single-owner destination and injected operation policy |
| RemoteError, validate_reply | Typed failure and response correlation checks |

[NodeCall](forge-remote/src/client/call.rs) carries Target, Envelope<NodeCommand>
and absolute expires_unix_ms. The expiry is preserved across adapters and
requires adequately synchronized clocks. validate_reply checks responder
identity, node identity, response header and payload validity. It does not
authenticate a response.

[Destination](forge-remote/src/destination.rs) registers the node-info route
on forge-core's typed bridge. dispatch_verified requires a subject obtained
from a trusted authenticated adapter. It rejects invalid subject tokens,
wrong targets and expired calls. dispatch_verified_before can shorten the
budget with a host-local monotonic deadline. Authorize independently decides
whether the subject may invoke the operation. Admission rechecks the deadline
after policy evaluation.

The destination is synchronous and single-owner. Trusted callbacks cannot
be preempted and their panics are not caught. Client implementations must
preserve metadata, enforce bounds, authenticate peers and avoid silent
retries; the trait alone cannot prove those properties.

## forge-remote-https: transport adapter

The default facade exposes HttpsClient, HttpsServer, register_client,
register_server, ClientFactory, ServerFactory and AssemblyError.
[Configuration](forge-remote-https/src/assembly/config.rs) supplies DER
certificate chains, PKCS#8 key bytes, trust roots, target identity and limits.
Credentials redact Debug output; callers still own secret custody and lifetime.

ClientConfig::MutualTls includes address and server name.
ServerConfig::LoopbackMutualTls includes client roots and explicit
CertificateIdentity mappings. TLS chain validation and exact verified leaf
mapping establish the subject; operation and project authorization remain
separate. Caller headers cannot establish authenticated identity.

Default Limits are 4096 body bytes and five seconds connection timeout.
The basic facade accepts body limits from 256 through 65,536 bytes and
positive timeouts up to 30 seconds. The extended gateway has its own
GatewayLimits; do not assume the basic facade's limits apply to every codec.

### Gateway extension

[gateway](forge-remote-https/src/gateway.rs) exposes GatewayCodec,
RequestMetadata, VerifiedContext, NodeCodec, GatewayLimits,
GatewayServerConfig, GatewayServerFactory, register_gateway_server,
GatewayServer and ServeOutcome.

GatewayCodec converts validated request metadata and bounded wire bytes
into an application-selected typed request, and encodes a typed result under
a byte limit. RequestMetadata is not authentication. VerifiedContext is
created internally after TLS verification and leaf mapping and exposes the
subject and deadline. GatewayServer::serve_next accepts a static codec and
trusted dispatch callback. The gateway configuration has an explicit
allow_non_loopback setting, distinct from the basic loopback facade.
Custom codec and dispatch code is trusted, not sandboxed or preempted.

| Optional module | Public surface and boundary |
| --- | --- |
| [ide](forge-remote-https/src/ide.rs) | IdeCodec, HttpsIdeClient, IdeClientConfig, IdeClientFactory, register_ide_client, MAX_JSON_NESTING |
| [source](forge-remote-https/src/source.rs) | SourceCodec; versioned source request/reply conversion with selection and response validation |
| [managed_write](forge-remote-https/src/managed_write.rs) | ManagedCall, ManagedReply, ManagedCodec, ManagedWriteClient, ManagedWriteFactory, register_managed_write_client |

SourceCodec rejects requests above 65,536 bytes and reply input above 8 MiB,
checks route/version and request/correlation identity, and validates the
decoded typed reply. Source text remains subject to the 1 MiB source cap.
ManagedCodec accepts only the managed-write route at version 1, bounds
request bytes to 65,536, validates project alias and caps encoded replies
at the smaller of the supplied limit and 8192 bytes. Decoding is not write
authorization.

## Integration flow

1. The host selects project roots, target identity, certificates, grants and
   limits at composition time.
2. Registration stages typed recipes; the host freezes the startup plan
   before creating selected resources.
3. A consumer prepares a target-bound call with route/version, correlation
   metadata and expiry.
4. The HTTPS adapter authenticates the peer, validates framing and decodes
   the selected typed operation.
5. The destination checks target, deadline and operation/project authority,
   then invokes the selected task through the application's dispatch path.
6. The task uses its injected rooted I/O capability; the response is encoded
   and checked against the original call before acceptance.

The basic node-info Destination is not a universal IDE router. Applications
must wire the optional IDE/source/write codecs and corresponding handlers
explicitly. No crate here provisions credentials or deploys the service.

## Verification

Run from the repository root using the peer workspace manifest:

```bash
cargo test --manifest-path src/rust/ide/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/ide/Cargo.toml --locked -p forge-ide --features remote,yaml,cli
cargo test --manifest-path src/rust/ide/Cargo.toml --locked -p forge-remote-https --features ide,managed-writes
# Unix native managed writer:
cargo test --manifest-path src/rust/ide/Cargo.toml --locked -p forge-ide --features managed-writes
```

Review rooted path rejection, stale digest rejection, inspection bounds,
wrong-target and expired-call rejection, reply correlation, certificate
identity mapping and operation denial before filesystem effects. Native
managed-write recovery, real transport integration and deployed host grants
need their own matching evidence. These commands are verification entry
points, not a claim that tests have been executed.
