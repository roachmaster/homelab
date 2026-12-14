# CI workspace

The CI set defines Forge's shared verification contracts and implements the
native service and protected execution host that use them. It covers pipeline
planning, queued verification, fixed-policy execution, evidence collection,
coverage measurement, and capture of release inputs.

There are two packages in this peer Cargo workspace. Use
[`src/rust/ci/Cargo.toml`](Cargo.toml) and its [lockfile](Cargo.lock) for commands;
the repository no longer has a shared `src/rust/Cargo.toml`.

Reviewed against [`main` at `58d1aae3`](https://github.com/roachmaster/homelab/commit/58d1aae338d35f90c0b9f1a04d0ffc88f67ef15f).
The descriptions below were checked against public exports, implementations,
policy declarations, tests, and consuming code. They describe source behavior,
not the configuration or health of a live installation.

## Packages and dependency boundaries

| Package | Purpose | Principal public surface | Normal dependencies within Homelab |
| --- | --- | --- | --- |
| [`forge-ci-common`](forge-ci-common/src/lib.rs) | Shared data, policy, hashing, and evidence-validation contracts. | `events`, `hmac`, `native_policy`, `pipeline_policy`, `release_inputs`, `strict_json`, `workspace_coverage`. | Kernel's `forge-core` and `forge-macros`. |
| [`forge-ci`](forge-ci/src/lib.rs) | Loopback service, verifier host, bundle/cache tools, and artifact capture. | `service`, `verifier`, `boot`, and re-exports of the common modules. | `forge-ci-common`; kernel's `forge-core` and `forge-clients` with `process`, `process-streaming`, and `fs`. |

`forge-ci` also re-exports `service` as `forge_ci_service` and `verifier` as
`forge_ci_verifier`; these are module aliases, not additional Cargo packages.
Its `boot::service` and `boot::verifier` paths expose the respective boot modules.

Common contracts have no built-in filesystem, process, or network adapter.
Some helpers still read the clock or invoke a caller-supplied file-reading
callback. The native package uses Unix/Linux process and ownership facilities.
Its service and verifier compile together; `test-doubles` exposes additional
test implementations rather than selecting an alternative production service.

`forge-scene` and `forge-work` are **development dependencies** of `forge-ci`,
used by BDD and receipt-consumer tests. A workspace dependency declaration alone
does not create a normal runtime edge. Both packages inherit edition 2021,
`publish = false`, and the workspace's `unsafe_code = "forbid"` lint.
See the [common](forge-ci-common/Cargo.toml) and [native](forge-ci/Cargo.toml)
package manifests.

## The system path

1. A caller can request a pure branch/main pipeline plan, or submit an action
   identity to the configured verification service. These are separate routes.
2. The service validates the submission, assigns a monotonic run number, and
   queues it. Repeating the same action and contract returns the existing run.
3. A single service worker invokes the installed verifier command with the
   action UUID. The command reads the previously prepared request and source
   bundle from its configured spool.
4. The protected host validates installed policy, source identity, accounts,
   and paths, then executes the fixed checks through its private build helper.
5. It records phase evidence, collects required coverage, captures successful
   main build artifacts, confirms cleanup, and writes its protected receipt.
6. The service records its observed outcome. Downstream work/publication and
   release consumers apply their own receipt, source, coverage, and promotion
   checks before accepting further actions.

An HTTP submission is queue admission. A returned plan describes required work.
A captured artifact inventory records actual build bytes. Each has a distinct
contract; release activation also requires the downstream protected checks.

## `forge-ci-common`: shared APIs

| Module | Main exports | Responsibility |
| --- | --- | --- |
| [`events`](forge-ci-common/src/events/mod.rs) | `JenkinsEventEmit`, `JenkinsEventEmitParams`, `JenkinsEventRecord`, `JenkinsDeliveryRecord`, `ConsumptionReceipt`, event/result/status enums, validation helpers. | Lifecycle event construction, canonical projections/digests, delivery records, and consumption receipts. |
| [`hmac`](forge-ci-common/src/hmac.rs) | `hmac_sha256`, `compute_hmac_sha256`, `verify_hmac_sha256`, `HmacError`. | HMAC-SHA256 over raw bytes and the `sha256=<64 lowercase hex>` header format. |
| [`native_policy`](forge-ci-common/src/native_policy.rs) | `NativeCiPhase`, `native_phases_for_scope`, `native_gate_contract`, `native_stage_evidence`, `verify_passing_phases`, `verify_main_release_receipt`, descriptor/hash helpers, `native_protects`. | Fixed executable phase contracts, derived evidence, protected-source classification, and receipt consistency. |
| [`pipeline_policy`](forge-ci-common/src/pipeline_policy.rs) | `PipelineScope`, `PipelineGate`, `PipelinePlan`, `plan_pipeline`, `AffectedMainBuild`, `LineCoverageThreshold`, `branch_line_threshold`. | Ordered planning contracts and the exact branch coverage threshold. |
| [`release_inputs`](forge-ci-common/src/release_inputs.rs) | `ReleaseRole`, `roles`, `verify_role`, `WorkspaceFiles`, `workspace_file_map`, `workspace_map_sha256`, `PeerBuild`, build-step/witness helpers. | Declared release roles, build commands, workspace identities, and inventory validation. |
| [`strict_json`](forge-ci-common/src/strict_json.rs) | `strict_parse`, `StrictJsonError::{Duplicate, Invalid}`. | UTF-8 JSON parsing that rejects duplicate keys, invalid/nonfinite numeric syntax, and trailing data. |
| [`workspace_coverage`](forge-ci-common/src/workspace_coverage.rs) | `WorkspaceCoverage`, `measured_receipt`, `qualifying_receipt`, collector argument constants, `peer_policy`. | Exact line counts and their action/source/policy bindings. |

The event `create` methods validate bounded fields and event-specific
requirements. DTO fields remain public, and `from_payload` extracts recognized
fields; arbitrary struct construction is not automatically validated. Names
containing `Jenkins` persist in these contracts for compatibility.

HMAC verification compares the decoded digest against the digest of the **raw
body**. Its wrappers distinguish empty secrets, missing/malformed signatures,
and mismatches. The caller owns transport byte limits. `strict_parse` is neither
a schema validator nor a canonicalizer, and has no separate body-size or
escaped-NUL rejection rule. Callers can apply stricter rules afterward.

### Policy versions and identity fields

There are multiple policy identities with different responsibilities:

| API / identifier | Meaning |
| --- | --- |
| `NATIVE_PROFILE = "forge-sdlc-jenkins-v4"` | Sealed verifier profile retained in requests and receipts. Its name does not identify the process currently running the checks. |
| `native_policy_descriptor()` / `native_policy_sha256()` | Descriptor version 2 for historical single-workspace builds, coverage, and inventory v1. Still recognized by the source. |
| `peer_policy_descriptor()` / `peer_policy_sha256()` | Descriptor version 4 for ten peer workspaces, manifest/lock hashes, inventory v2, three WASM modules, and peer coverage policy v2. |
| `cutover_policy_descriptor()` / `cutover_policy_sha256()` | Archived descriptor version 3 for an earlier peer build; retained for evidence replay, not a currently accepted service/verifier policy selection. |
| `PIPELINE_PROFILE = "forge-native-pipeline-v5"` | Separate branch/main planning contract. Returning this plan does not execute it or grant verifier admission. |

Native and current peer descriptors use the same v4 profile and logical phase
sequence. Their release-input and measurement identities differ. Historic
single-workspace command declarations remain sealed compatibility data; they
are not the commands to use for the present checkout. Source:
[native policy](forge-ci-common/src/native_policy.rs),
[native declaration](forge-ci-common/resources/native_policy.yaml), and
[pipeline declaration](forge-ci-common/resources/pipeline_policy.yaml).

Keep the **profile reference** separate from the **cryptographic manifest hash**.
`native_gate_contract(scope)` returns a label such as
`forge-sdlc-jenkins-v4:main`. The sealed verifier request/receipt stores that label
in its historically named `gate_manifest_sha256` field. In contrast, the service's
`ManifestContract.gate_manifest_sha256` is a real 64-hex SHA-256, produced by
`native_manifest_sha256_for_policy`; `gate_profile_ref` preserves the label.
The actual hash binds scope, profile, policy digest, coverage rules, and phases.
See [service manifest construction](forge-ci/src/service/pipeline/manifest.rs).

### Planning and coverage contracts

`PipelineScope` has `Branch` and `Main`. The v5 branch plan orders formatting,
imports/re-exports, compilation, unit tests, component tests, in-memory
integration, and line coverage. The main plan orders formatting,
imports/re-exports, affected-build planning and compilation, QA, Playwright,
PostgreSQL integration, and candidate K3s smoke. `AffectedMainBuild` supplies
the corresponding repository-tool arguments; it does not launch that tool.

Stage 1 approval uses only two passing evidence artifacts from the prescribed
suites: a unit test run and an in-memory component test report for the exact
candidate tree. The verifier plan can include compilation, static checks, and
coverage measurement. The [Two-Evidence Merge Law](../../../AGENTS.md#stage-1-feature-approval)
and [feature-merge policy](../runtime/forge-work/src/branch_guardian/feature_merge.rs)
define the merge decision.

For example, in a Rust consumer of `forge-ci-common`:

```rust
use forge_ci_common::pipeline_policy::{
    branch_line_threshold, plan_pipeline, PipelineScope,
};

fn main() {
    let plan = plan_pipeline(PipelineScope::Branch);
    assert_eq!(plan.scope, PipelineScope::Branch);
    let threshold = branch_line_threshold();
    assert!(!threshold.accepts(8_500, 10_000));
    assert!(threshold.accepts(8_501, 10_000));
}
```

The branch threshold is **strictly greater than 85%** using integer arithmetic.
Empty totals, covered counts above measured counts, and exactly 85% fail.
`WorkspaceCoverage::qualifies` checks action/source identities and counts;
`measured_receipt` additionally binds the embedded proof to the receipt's policy
manifest, and `qualifying_receipt` applies the threshold. The caller must obtain
the enclosing receipt through its trusted custody path.

The native peer collector validates paired LLVM JSON and LCOV reports for all
ten workspaces, then unions **tracked source path plus executable line number**.
A line covered in any peer is covered once; percentages are not added and shared
source is not double-counted. Object/profile identities must remain unchanged
between exports. The contract names `cargo-llvm-cov` 0.9.2 and the metric
`tracked-source-executable-line-union-v1`. It covers the selected default-feature
tests and excludes the declared registry/test/example/bench paths; it is not
proof that every feature or every source line was instrumented. Aggregation
lives in [peer_coverage.rs](forge-ci/src/verifier/host/peer_coverage.rs).

## `forge-ci::service`: queue, API, and supervision

### Construction and operating modes

[`service::boot::register`](forge-ci/src/service/boot/registration.rs) returns a
`PreparedGroup<CiServiceRecipe>` without opening resources. Normal composition
stages the client facade before the service, freezes the registry, extracts
`(((), facade_factory), recipe)`, creates the facade, then calls
`recipe.bind(facade).create()`.

| Mode | Required facade bindings | Behavior |
| --- | --- | --- |
| `ServiceMode::Verification` | Facade, filesystem, process streaming. | Loads persisted state, starts one verifier worker, and accepts submissions/cancellation. This is the default. |
| `ServiceMode::Planning` | Facade only. | Uses an empty in-memory ledger, starts no verifier worker, and requires an empty `check_command`. Submit/cancel are rejected. |

Both modes serve HTTP and expose `ci.pipeline.plan`. Resource acquisition happens
in `CiServiceFactory::create`, which binds the listener and starts the applicable
threads. `RunningCiService` exposes `bound_addr`, `engine`, and `stop`; dropping
it calls `stop`. Shutdown joins the accept thread and execution worker, but does
not individually track/join every spawned HTTP request thread.

### Public Rust surfaces

| Namespace | Main APIs |
| --- | --- |
| [`service::config`](forge-ci/src/service/boot/config.rs) | `ServiceConfig`, `ServiceMode`, `ConfigError`, `load_config_file`. |
| [`service::boot`](forge-ci/src/service/boot/mod.rs) | `register`, `CiServiceRecipe`, `CiServiceFactory`, `RunningCiService`, `BootError`, binding constants. |
| [`service::bridge`](forge-ci/src/service/publisher/bridge.rs) | `build_bridge`, `VerifierBridge`, `CiServicePayload`, `CiServiceKind`, `CiServiceResponse`, argument types, route constants, `TokenAdmission`, `VerifiedCallerContext`. |
| [`service::ledger`](forge-ci/src/service/queue/ledger.rs) | `DurableLedger`, `EnqueueRequest`, `RunRecord`, `RunStatus`, `Verdict`, state/completion types and errors. |
| [`service::manifest`](forge-ci/src/service/pipeline/manifest.rs) | `ManifestContract`, `build_manifest_contract`, `validate_manifest_hash`, canonical JSON/hash helpers. |
| [`service::supervisor`](forge-ci/src/service/supervisor/mod.rs) | `SupervisorEngine`, `EngineStats`, `now_ms`. |
| [`service::http`](forge-ci/src/service/http/mod.rs) | `bind_loopback`, `serve`, `token_fingerprint`. |

Many names also have direct `service` re-exports. Use
`service::config::ServiceMode` and
`service::bridge::{PipelinePlanArgs, ROUTE_PIPELINE_PLAN}` for those specific
types/constants; they are not direct `service` re-exports.

### HTTP and typed routes

The configured service binds IPv4 `127.0.0.1` and uses plaintext HTTP/1.1.
The default configuration helper chooses port 8792; port 0 is available for
test fixtures. These endpoints are implemented in
[http/server.rs](forge-ci/src/service/http/server.rs):

| Endpoint | Authentication and result |
| --- | --- |
| `GET /readyz` | Unauthenticated; reports whether the engine is stopping. It does not probe verifier executability, storage, or queue progress. |
| `GET /health` | Bearer token; reports mode, profiles, policy pin, and engine statistics. |
| `POST /forge/v1/dispatch` | Exactly one matching bearer Authorization header; invokes a typed route. |
| `GET /v1/history` | Bearer token; returns JSON or an HTML history view when requested with `Accept: text/html`. |

Dispatch requires `Content-Type: application/json`, `Forge-Envelope-Version: 1`,
`Forge-Contract-Version: 1`, `Forge-Destination`, and `Forge-Request-Id`.
`Forge-Correlation-Id` is optional. Unknown `Forge-*` headers, duplicate dispatch
Authorization headers, unsupported transfer encoding, and inconsistent
destination/kind declarations are rejected. Declared bodies are limited to
1 MiB; strict JSON parsing is followed by a service-specific NUL check.
Argument DTOs do not all reject unknown fields.

All six routes use contract version 1:

| Destination | Argument type / fields | Result |
| --- | --- | --- |
| `ci.verifier.submit` | `SubmitArgs`: canonical `action_id`, `branch_scope`, `verification_profile`, optional `gate_manifest_sha256`. | New or existing run, with `created` indicator. |
| `ci.verifier.status` | `RunLookupArgs`: run number and/or action ID. | Run record, queue depth, active run. |
| `ci.verifier.result` | `ResultLookupArgs`: lookup plus `include_output` (default true). | Run record and optionally retained output. |
| `ci.verifier.cancel` | `RunLookupArgs`. | Cancellation request result and current record. |
| `ci.verifier.history` | `HistoryQueryArgs`: optional limit, scope, status. | History and queue/run counters. |
| `ci.pipeline.plan` | `PipelinePlanArgs`: `scope` is `branch` or `main`. | The v5 profile and ordered plan; no run is enqueued. |

At least one lookup ID is required; if both are supplied they must identify the
same run. A new submission returns HTTP 202; replay and other successes return
200. Request, conflict, absence, and storage failures map to 400, 409, 404, and
503 respectively. The body may be the argument object directly or an object
containing `payload`.

Example request to an already running, configured service. Set
`FORGE_CI_SERVICE_TOKEN` in the client environment to that service's configured
bearer token, including when the daemon loaded it from a token file:

```bash
curl --fail-with-body http://127.0.0.1:8792/forge/v1/dispatch \
  --header "Authorization: Bearer ${FORGE_CI_SERVICE_TOKEN}" \
  --header 'Content-Type: application/json' \
  --header 'Forge-Envelope-Version: 1' \
  --header 'Forge-Contract-Version: 1' \
  --header 'Forge-Destination: ci.pipeline.plan' \
  --header 'Forge-Request-Id: example-plan-1' \
  --data '{"scope":"branch"}'
```

HTTP verifies the token before supplying `VerifiedCallerContext` to the bridge.
`TokenAdmission` checks that host-supplied boolean; it is not a second bearer
verifier or a per-user ownership policy. `/health` and `/v1/history` accept a
matching Authorization value among the supplied values, while dispatch requires
exactly one. The server limits active request threads to 24 and applies socket
timeouts; the verifier still has one execution slot per engine.

### Configuration, persistence, and outcomes

`load_config_file` reads strict JSON through `FsOps`, rejects unknown startup
fields, and loads a token from `token_file` or `FORGE_CI_SERVICE_TOKEN`.
Configuration loading performs file/environment I/O before effect-free staging.

| Setting | Current contract |
| --- | --- |
| `policy_sha256` | Verification accepts the implemented native or current peer policy digest. The default helper selects the native digest. |
| `state_dir`, `results_root` | Absolute paths without parent traversal. |
| `check_command` | Verification requires an absolute executable; the action UUID is appended. Planning requires no command. |
| Bearer token | At least 16 bytes, with no whitespace/control characters after loading trims it. |
| `timeout_seconds` | Default 3,600; accepted range 1–14,400. |
| `max_output_bytes` | Default 8 MiB; accepted range 1 KiB–64 MiB. |
| Retained logs | Default 128 MiB total and 32 log files. |
| `max_history_entries` | Default 200; bounds returned history rather than total ledger size. |
| Shutdown grace | JSON loading defaults to 15 seconds; `default_for_state_dir` uses 5 seconds. |

The installed policy must match the candidate's source layout. Verification of
this peer-workspace checkout requires the corresponding peer descriptor and pin;
the helper's default native digest preserves the historical single-root contract.

`DurableLedger` writes `<state_dir>/ledger.json`, preserving FIFO queue order,
run numbers, run records, and an action index. Reusing an action with the same
scope/profile/manifest is idempotent; conflicting intent fails. On restart,
previously running records become interrupted with failed verdict and
unconfirmed cleanup; queued records remain queued. Running work is not
automatically rerun.

Persistence uses temporary-file replacement, with no file/directory fsync or
cross-process writer lock. Some worker persistence failures are suppressed, and
in-memory mutation is not fully rolled back on write failure. Use one engine
owner per state directory; this ledger is not a transactional database. Queue
depth and total record retention are not bounded by history/log settings.
Log retention removes log files, not run records. See the
[ledger](forge-ci/src/service/queue/ledger.rs) and
[supervisor](forge-ci/src/service/supervisor/engine.rs).

The supervisor captures bounded retained stdout/stderr, while counting and
hashing the full observed stream. A truncated log's bytes therefore need not
match the full-stream digest. Timeout/cancellation/shutdown initiate child
termination and cleanup; active cancellation returns before the run finishes.

A passed service run requires exit zero, confirmed child cleanup, and a receipt
at `<results_root>/<action_id>.json`. The service checks action, passed status,
cleanup, policy, and scope/profile when supplied as strings. An absent policy
field falls back to the native policy digest; a supplied invalid or mismatched
policy is rejected. It does not independently
validate every protected receipt field or compare the receipt's gate-manifest
field. Full phase/source/coverage acceptance belongs to the protected verifier
and downstream receipt consumers. This service verdict must be interpreted at
that narrower boundary.

## `forge-ci::verifier`: protected execution and evidence

### Public API and construction paths

| API | Role |
| --- | --- |
| `verifier::{Config, ActionRequest, Launcher}` | Installed configuration, closed action request, and fixed launcher selection. |
| `verifier::{register, HostFactory}` / `verifier::assembly` | Normal installed-host registrar/factory, re-exported from `boot::assembly`. |
| `VerificationHost<P, E>` | `new`, `with_env`, and `run(action, cancellation) -> Result<Value, String>`. |
| `ExecutionRequest`, `ExecutionResult`, `ProcessAuthority`, `NativeProcess` | Typed process execution, explicit authority, deadlines, output bounds, and interruption evidence. |
| `HostEnv`, `NativeHostEnv`, `HostEnvRequest`, `HostEnvResponse`, `ResolvedAccounts`, `RunLocks`, `LockWait` | Host accounts, protected paths, locks, clocks, and observation seams. |
| `verifier::boot::{register, register_with, Config, Factories, GenericFactories, HostRecipe}` | Additional process/stage/filesystem/host factory bundle, with typed boot errors and optional memory implementations. |
| `verifier::bundle` | `Bundle`, `Selection`, pipeline configuration and installation helpers for the verifier and offline registry. |
| `verifier::{cargo_cache, cargo_session, cargo_publication}` | Controlled cache identities, leases, snapshots, publication, and recovery. |
| `ArtifactIdentity`, `ArtifactSealRequest`, `ArtifactExport`, `seal_portal_artifacts`, `capture_release_artifacts`, `capture_for_policy` | Actual portal and release-role artifact capture. |
| `measure_checkout_coverage`, `public_main`, `private_child_main` | Diagnostic measurement and public/private executable entry points. |

The exports are defined in [verifier/mod.rs](forge-ci/src/verifier/mod.rs).
Keep the two `register`/`HostFactory` paths qualified. `public_main` uses
[`verifier::register`](forge-ci/src/verifier/boot/assembly.rs), not the broader
[`verifier::boot::register`](forge-ci/src/verifier/boot/registration.rs).

`boot::register_with` exposes process, stage, and filesystem doubles, but its host
factory injects only the process into `VerificationHost`. Host-environment
substitution uses `VerificationHost::with_env`; protected filesystem work also
uses checked internal helpers. `SystemVerifierFs` retains a work-root label but
does not constrain every supplied path to that root. These boot clients should
not be described as complete filesystem confinement or full-host I/O substitution.

### Admission and execution

Installed config schema version 1 requires result version 4. `ActionRequest`
version 4 carries canonical action/workflow/correlation UUIDs, project alias,
candidate commit/tree, expected main, bundle digest, gate/profile identity, and
branch scope. The request chooses identity; the installed verifier chooses
commands, accounts, helpers, and execution configuration.

Valid scope forms are `main`, `detached`, and canonical `branch/<slug>`.
Raw Git names such as `feature/dot` are not scope values. Main requires the
candidate to equal expected main and the installed configuration to have
`portal_artifact_export = true`. A named
branch can coincide with main's commit and still receives branch checks.
Admission is implemented in [admit.rs](forge-ci/src/verifier/admission/admit.rs).

The normal [host lifecycle](forge-ci/src/verifier/host/lifecycle.rs):

1. Verifies installed executable/helper/policy pins, protected metadata,
   distinct build/submitter identities, and the captured request/bundle.
2. Acquires execution/action locks. An existing protected receipt can be
   replayed only for the same captured request digest.
3. Admits the complete Git tree before materializing source, checks candidate
   identity and configured ancestry, and creates controlled output locations.
4. Executes fixed phases in order through the pinned private helper. Failure
   blocks later phases, whose evidence remains `not_run`.
5. Collects required line evidence and, after successful main checks, builds
   the declared release-role outputs and portal artifacts.
6. Checks source cleanliness, quiesces build processes, seals eligible outputs,
   and performs cleanup independently of the exhausted execution deadline.
7. Commits a protected result with explicit failure/null, phase evidence,
   source identity, cleanup, log digest, and applicable coverage/artifact data.

`native_stage_evidence` derives results from the exact ordered check prefix,
including argv and return codes. Passing evidence requires all expected checks
and explicit `failure: null`; stdout markers cannot replace it. The native
process boundary clears the environment, limits captured output, supervises a
process group, and observes cancellation. The Linux private helper establishes
its namespace/session and unprivileged credentials before executing the selected
command. These are specific privilege boundaries, not a general-purpose
filesystem sandbox. See [process](forge-ci/src/verifier/process/native.rs),
[private child](forge-ci/src/verifier/process/child.rs), and
[source admission](forge-ci/src/verifier/source/prepare.rs).

Progress and final evidence are written under the protected result root,
including `<action>.progress.jsonl` and `<action>.json`. The legacy
[`StageTransport`](forge-ci/src/verifier/stage/emit.rs) is currently an offline
no-op with a deadline check; it does not publish events to the retired TCP
endpoint. `SystemStageEmitter` similarly validates a stage ID and returns an
acceptance flag. Those calls do not establish external event delivery.

### Artifacts, release roles, and diagnostic coverage

Release capture seals actual portal files and the fixed role inventory after
build processes are quiescent. The declared roles are portal, MCP, source-agent,
CI, and PostgreSQL proxy; their packages, binaries, namespaces, and features
come from the compiled
[release-role declaration](../../resources/deploy/k8s/charts/forge-jetstream/files/release-roles.json).
Candidate input cannot select an arbitrary release package or namespace.

Peer inventories bind all ten workspace manifests/locks, the exact build steps,
source, policy, and binary hashes. `verify_role` compares a rebuilt binary and
inventory against the caller's authenticated main result. Sealing/capture alone
does not grant release-ready or activation authority; protected smoke and
promotion remain downstream. See
[release capture](forge-ci/src/verifier/release_inputs/capture.rs) and
[K3s smoke provenance](../infrastructure/forge-k8s/src/runtime_release/ci_smoke/provenance.rs).

`measure_checkout_coverage(output, expected_revision)` measures from the
repository root with clean tracked source, requires a new output directory, and
checks the revision again after collection. It produces `evidence.json`,
`lines.lcov`, and `summary.json`, with the summary written only on completion.
It uses the peer line union and disables disposable PostgreSQL for that
measurement. Its `collector: "checkout"` evidence is diagnostic and is not a
protected acceptance receipt. See
[checkout_coverage.rs](forge-ci/src/verifier/host/checkout_coverage.rs).

## Executables and operational boundaries

Cargo exposes six binaries, including the automatically discovered coverage
binary under `src/bin`:

| Binary | Interface and purpose |
| --- | --- |
| [`forge-ci-service`](../runtime/forge-ci-service/src/main.rs) | `--config <path>`, or `FORGE_CI_SERVICE_CONFIG` when no arguments are supplied. Loads configuration and serves until SIGINT/SIGTERM. |
| [`forge-ci-check`](forge-ci/src/verifier/bin/forge-ci-check.rs) | Installed general launcher for one canonical action UUID; fixed `/etc/forge-ci/pipeline.json`. |
| [`forge-native-ci-check`](forge-ci/src/verifier/bin/forge-native-ci-check.rs) | Same host entry point with native launcher identity and `/etc/forge-ci/native-pipeline.json`. |
| [`forge-ci-build-child`](forge-ci/src/verifier/bin/forge-ci-build-child.rs) | Private privileged setup helper selected by the verifier; not an independent candidate-command CLI. |
| [`forge-ci-cache-clear`](forge-ci/src/verifier/bin/forge-ci-cache-clear.rs) | Root operator tool: `--all` or `--project <alias>`, optional `--scope <scope>` with a project and `--config <path>`; removes selected cache data under executor/cache locks. |
| [`forge-ci-coverage`](forge-ci/src/bin/forge-ci-coverage.rs) | `<new-evidence-directory> [expected-commit]`; diagnostic coverage across all peer workspaces. |

Both check launchers support `--describe-policy` and `--describe-peer-policy`
from an uninstalled build. Actual execution additionally verifies the installed
`/usr/local/libexec` executable identity and protected configuration. A Cargo
build or local `--describe` call does not qualify an installed verifier run.

Deployment consumers are under `src/resources/deploy`. The
[runtime chart](../../resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml)
and [native CI chart](../../resources/deploy/k8s/charts/forge-native-ci/templates/runtime.yaml)
define their service wiring. The
[CI smoke template](../../resources/deploy/k8s/charts/forge-runtime-smoke/templates/ci.yaml)
deliberately uses planning mode.

## Consumers and verification

| Consumer | Integration |
| --- | --- |
| [Work publication CI client](../runtime/forge-work/publication/src/trusted_delivery/ci_service_client.rs) | Submits actions, observes service runs, and requests cancellation. |
| [Workspace receipt reader](../runtime/forge-work/worker/src/workspace_sync/verification_receipt.rs) | Consumes protected evidence with the expected action/source/scope. |
| [Portal release proof](../infrastructure/forge-host/src/portal_release_actor/actor/main_proof.rs) | Checks the main receipt before release work. |
| [GitHub ingress HMAC](../runtime/forge-work/src/github_ingress/hmac.rs) | Uses the common raw-byte HMAC implementation with transport-specific limits. |

Run development checks from the repository root with the
[pinned toolchain](../../../rust-toolchain.toml). These commands identify existing
targets and their required features:

```bash
# Shared policy, event, inventory, JSON, HMAC, and coverage contracts.
cargo test --manifest-path src/rust/ci/Cargo.toml --locked -p forge-ci-common

# Native library tests and exposed memory implementations.
cargo test --manifest-path src/rust/ci/Cargo.toml --locked \
  -p forge-ci --features test-doubles --lib

# Effect-free registration and injectable boot component contracts.
cargo test --manifest-path src/rust/ci/Cargo.toml --locked \
  -p forge-ci --features test-doubles --test bdd_boot

# Service and planning acceptance scenarios.
cargo test --manifest-path src/rust/runtime/Cargo.toml --locked \
  -p forge-ci-service --test bdd_forge_ci_service --test bdd_forge_pipeline_ci

# Real loopback/process service fixtures and supervisor checks.
cargo test --manifest-path src/rust/runtime/Cargo.toml --locked \
  -p forge-ci-service --test e2e_service --test offline_cli_and_supervisor

# Verifier boundary and host/profile fixtures.
cargo test --manifest-path src/rust/ci/Cargo.toml --locked \
  -p forge-ci --test host_boundaries --test offline_verifier_host_and_profile

# Inspect the compiled peer policy without starting a verification action.
cargo run --manifest-path src/rust/ci/Cargo.toml --locked \
  -p forge-ci --bin forge-native-ci-check -- --describe-peer-policy
```

Useful source evidence includes
[service end-to-end fixtures](../runtime/forge-ci-service/tests/e2e_service.rs),
[planning BDD](../runtime/forge-ci-service/tests/bdd_forge_pipeline_ci.rs),
[boot BDD](forge-ci/src/verifier/tests/bdd_boot.rs),
[host boundary tests](forge-ci/src/verifier/tests/host_boundaries.rs),
[receipt round trips](forge-ci/src/verifier/host/tests/receipt_roundtrip.rs),
[peer coverage tests](forge-ci/src/verifier/host/tests/peer_measurement.rs), and
[release inventory replay](forge-ci-common/src/release_inputs/tests.rs).
Local loopback or scripted-host tests do not certify privileged installation,
live PostgreSQL/broker behavior, or K3s activation; those require their matching
protected execution evidence.
