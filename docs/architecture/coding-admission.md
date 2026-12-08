# Coding-agent workflow

Configured autonomous projects use the
[cross-agent author/reviewer coordinator](../proposals/forge-autonomous-agent-workflow.md).
One assignment automatically advances through planning, independent agent review,
bounded revision, implementation, checks and authorized merge. The manual decision
operations documented below remain available for manual and legacy tasks.

**Source checkpoint:21 November2026.** Current source supports schema23, native
`forge-coding-v10`, the opt-in `forge-coding-agy-unattended-v1` Gemini policy,
external `forge-external-db-v2` and atomic browser ABI12.
The [external author/reviewer workflow](external-agent-workflow.md) implements
Muse's PostgreSQL assignments, real native Codex review tasks, bounded revisions,
exact-source Jenkins verification and trusted automatic merge. Each root envelope
shows durable correlation and paged event history; internal workflow tasks remain
reachable through actual links. Native process proofs are never invented for an
external artifact. Legacy/manual tasks keep their original recipe and controls.
Work and Usage remain independently configured. Source implementation and owned
fixture validation do not certify live activation; see the dated
[deployment checkpoints](../design/implementation-status.md#observed-deployment-checkpoint).

The [dispatch design](../proposals/forge-coding-agent-dispatch.md) and
[usage design](../proposals/forge-agent-usage.md) retain the sequence diagrams and
explain how the implementation maps to the original design.

## Portal and ownership

Home links to `/#agents`; `/agents` redirects to that declared same-tab view.
Existing global navigation stays compact. Rust/WASM owns selection, drafts,
request guards, actions and polling; generated main JavaScript renders and passes
actions, and generated I/O worker JavaScript performs admitted requests. The
browser ABI is **12**, while the HTTP contract stays version **1**. Deploy the
HTML/CSS/JavaScript/WASM bundle atomically.

The catalog supplies permitted projects, their worker-observed Git revisions,
configured provider/model profiles and available modes. Users select catalog
entries rather than typing repository paths, model commands or commit hashes.
A fresh worker advertisement establishes readiness; a launcher does not.

| Composition owner | Injected collaborator | Authority and lifetime |
| --- | --- | --- |
| Rust host bootstrap | Optional Work and Usage configurations → factories → host-owned relays | Validate/freeze before creation. Session, Origin, CSRF, strict envelope and independent project/profile/mode grants precede private I/O. |
| Private runner bootstrap | `WorkServiceFactory` and `UsageServiceFactory` with injected stores | Each capability is explicitly enabled. An absent configuration returns `None` with no file, database or CLI effects. The existing authenticated `POST /v1/dispatch` remains the single private entry point. |
| Runner stores | `WorkStore` and `UsageStore` with connection factories | Short owner/project/profile-scoped transactions; no provider credentials, direct CLI execution or caller-supplied owner. |
| Native worker bootstrap | `CodingWorkerFactory`, `WorkerDB`, executor/workspace factories and optional `UsageCollector` | Receives ready ports, never a global registry. Scoped database credentials stay in the parent; no inherited DB, bearer or API keys enter CLI environment. |
| Trusted reconciler | Separate reconciler connection and narrow functions | Verifies the old scope stopped and the locked workspace digest before issuing a resume receipt. It does not automatically restart work. |

Pure DTOs, policy values and reducers do not need empty registrars. Configuration
and factory selection determine effects; worker code never retrieves dependencies
from a global registry.

## Unattended Gemini execution

`forge-coding-agy-unattended-v1` is an explicit Antigravity-only policy selected
through the configured API profile and a matching worker's `resource_profile`.
The CLI receives `--dangerously-skip-permissions` and can read files exposed by
its outer execution namespace without a headless approval prompt. The installed
AGY1.5.12 help and the [headless CLI contract](https://antigravity.google/docs/cli/headless)
define this flag as automatic approval of tool requests. It is not a root login
or permission to publish source without the normal workflow.

The systemd supervisor retains the unprivileged UID, capability drop, hidden
database/configuration paths, bounded lifetime, cancellation and observed scope
cleanup. Plan/review source remains read-only; implementation writes use the
owned task workspace. CLI permission settings must not be treated as the outer
filesystem boundary when automatic approval is enabled.

The P10 policy and digest remain unchanged. Its workers still use the original
scoped tool rules, and frozen Codex/Muse reviewer recipes remain valid. A worker
selected for the new policy accepts only its exact AGY recipe; profile names or
an agent's text do not grant unattended execution. Switching a blocked task to
the new policy uses ordinary Resume with its current revision, a genuine stopped
workspace reconciliation receipt and an idempotency key. Previous attempts and
their original permission outcomes remain in history.

## Single gateway and wire contract

Public `POST /forge/v1/dispatch` relays through the admitted Rust host to private
`POST /v1/dispatch`. Require `Forge-Destination`, `Forge-Envelope-Version: 1`,
`Forge-Contract-Version: 1`, and `Forge-Request-Id` matching body `request_id`.
Unknown or duplicate fields and mismatched kinds are rejected. Responses use
`{"protocol_version":1,"event":{"kind":"...","request_id":"..."}}`.

All Work bodies except `work_catalog` require `project_alias`. Task IDs are
canonical UUIDs, base revisions are 40 lowercase hex characters, and digests are
64 lowercase hex characters. Revisions/sequences remain JavaScript-safe integers;
event sequence is independent of task revision.

| Destination | Success | Implemented behavior |
| --- | --- | --- |
| `ide.work.catalog` | `200 work_catalog` | Grants-filtered projects, profiles, model/modes and fresh worker readiness; no host paths or auth files. |
| `ide.work.submit` | `202 work_submitted` | Immutable intent/recipe receipt after task, first event and notification commit. |
| `ide.work.get` | `200 work_opened` | `event.task` contains scoped task details, nullable attempt, published result and current reconciliation receipt. |
| `ide.work.list` | `200 work_listed` | Bounded task summaries and scoped keyset cursor; no full prompt in lists. |
| `ide.work.events` | `200 work_events` | Ordered events strictly after the supplied sequence, plus current status/revision. |
| `ide.work.cancel` | `200 work_cancel_recorded` | Queued work cancels immediately; running work becomes `cancel_requested` until stop is established. |
| `ide.work.result` | `200 work_result_page` | Manifest-bound UTF-8 page of a published immutable result. |
| `ide.work.accept` | `200 work_accepted` | Explicitly accepts stopped `awaiting_review` work as `completed`; never merges code automatically. |
| `ide.work.resume` | `202 work_resumed` | Explicit user action requiring revision, selected admitted profile and a current trusted reconciliation receipt. |
| `ide.work.plan.decide` | `202 work_plan_decided` / `200` for Cancel | Resume approves the exact saved Plan for implementation; Revise queues a new Plan with feedback; Cancel preserves history and ends the workflow. |
| `ide.work.review.decide` | `200 work_review_decided` | Independent approval, bounded repair, infrastructure retry, handoff or cancellation of current review work. |
| `ide.work.repair` | `202 work_repair_submitted` | A later correction creates a linked task from the exact candidate and preserves the completed parent. |
| `ide.work.publication.retry` | `200 work_publication_retry_queued` | Append a same-artifact publication retry after source and remote identity checks. |

Prompt limit is 8,192 UTF-8 bytes; acceptance criteria 2,048; raw request ceiling
16,384 including JSON escaping. Lists default to 20/max 50; event pages default
to 50/max 100. Disabled supported routes return sanitized `503 unavailable`;
unsupported destinations return `404`. Cross-owner/project reads are `404`,
denied grants `403`, invalid input `400`, and replay/revision/review conflicts
`409`. The host validates upstream reply shape, scope and correlation.

## Plan decisions and checked PR publication

A stopped, published result from a task in **Plan** mode offers **Resume**,
**Revise**, and **Cancel**. A previously accepted Plan remains actionable so the
old Accept button does not strand existing work. The decision binds the current
task revision, exact plan attempt and SHA-256, selected profile, idempotency key
and review note. Resume independently requires implementation grants; Revise
requires planning grants and nonempty feedback. Cancel requires project/owner
authority without a live model or fresh worker advertisement.

The decision ledger preserves the source plan and old attempt recipes. Resume
queues a new implementation attempt on the same owned task workspace; Revise
queues planning again. The trusted parent loads the immutable source plan into
a read-only scratch file, verifies its digest, and supplies the current decision
and feedback as agent instructions. Feedback is not merely an audit note.
Generic recovery Resume does not promote a completed plan, and result acceptance
does not silently approve implementation. A public plan milestone during an
already-running implementation is progress, not another approval gate.

```mermaid
flowchart LR
  Plan[Plan ready] -->|Resume| Code[Implementation]
  Plan -->|Revise with feedback| Revision[Updated plan]
  Revision --> Plan
  Plan -->|Cancel| History[Cancelled; history retained]
  Code --> Verify[Isolated checks]
  Verify -->|Verified failure within opted-in budget| Feedback[Bounded feedback]
  Feedback --> Code
  Verify -->|Checks pass| Approval[Independent review and approval]
  Approval --> PR[Feature branch and PR to main]
  PR --> CI[Required hosted checks on exact head]
  CI --> Accept[Explicit task acceptance]
  Accept --> Review[Separate merge decision]
```

Implementation runs with no GitHub publication authority. After a coherent
result, confirmed scope stop and trusted workspace reconciliation, an idempotent
review job identifies the approved plan, implementation attempt and exact
workspace digest. Failed checks can return source-bound feedback within the
owner's frozen repair budget. A local pass still requires independent approval
before publication. Recovery of a missed queue handoff requires the same review
authorization and cannot bypass it or replay a model invocation.

The selected publication factory injects workspace-snapshot, Git, verification,
GitHub and persistence ports. It inspects the locked receipt-bound workspace,
imports actual tracked/new source into a separate private checkout, creates a
generated feature branch, and checks the committed candidate against current
main. Conflicts, missing changes or failed checks block publication. Checks run
in their own PID/mount/network scope with a scratch HOME, no CLI/GitHub/DB
credentials, and read-only Git administration. Its private loopback supports
owned test fixtures without exposing the host portal/API or external endpoints. Only the trusted parent may push the generated
branch and create its PR. It cannot push directly to main, force-push or merge.

The job stores its branch, exact commit and PR URL. Read-first reconciliation
checks the expected remote branch/head before any retry; ambiguous publication
does not cause blind duplicate writes. The portal displays the actual pending,
checking, publishing, published or failed state and polls active publication even
when the model's result is already ready. Merging remains a separate decision.

The feedback contract originated in policy5 and additive migration15. The current
release coordinates schema22, matching admission/worker/publication configuration
and the atomic ABI12 host/assets bundle. Prior policies and immutable
plans/results/receipts remain preserved.
Completed implementations receive later corrections through linked repair tasks.

## Durable execution and explicit recovery

Admission serializes capacity/idempotency decisions per owner/project. Exact
intent replay is checked before capacity and recipe resolution; current grants
still apply. A task, sequence-1 event and empty
`pg_notify('forge_coding_jobs', '')` commit together. Notifications carry no
prompt and only wake work discovery; committed rows are authoritative.

Execution-capable profiles pin recipe **version 2**, including backend, explicit
model, mode, resource profile, `generation_token_limit: null` and immutable
`policy_digest`. The worker validates the complete canonical recipe against
`forge-coding-v5` before workspace creation or CLI spawn. This explicitly versioned
policy approves Gemini commands, scoped implementation writes and read-only
documentation URLs without headless approval prompts. Plan/review remains
read-only; OS isolation and database/canonical-source masks remain unchanged.
Earlier migrations preserve policy 1 through policy 4 history while exact
advertised policy digests keep claims separate. Previous attempts retain their
original policy; new feedback context requires the matching worker and frozen recipe policy.
Admission-era version-1
recipes remain readable and are never silently upgraded or executed.

The worker claims with `FOR UPDATE SKIP LOCKED`, uses a 60-second database-time
lease and renews every 10 seconds through setup, execution and cleanup. A durable
workspace reservation and OS file lock allow one writer. The first attempt uses
an isolated Git worktree at the approved base. Plan/review mounts it read-only;
implement can write only the approved isolated tree and its Git metadata.

Only the configured real CLI binary is invoked with fixed argument structure,
`shell=False` and a sanitized environment. Unrelated submissions start fresh;
Antigravity may reuse an explicitly resumed task's parent-verified conversation
through `--conversation UUID`. Never use the global latest `--continue`, because
all child scopes share the same mounted workspace pathname. Codex stays ephemeral.
Native provider/model
limits apply. No Chat/Mail/llama.cpp completion cap is inherited, and no purchased
credit fallback, automatic account rotation or implicit conversation continuation
is enabled. A successful exit alone is insufficient: the parser requires a
coherent owned final result, nonempty text, no unresolved permission/error state
and confirmed process-scope stop.

The selected worker factory injects an Antigravity session provider. A private
bounded hint binds task/project/workspace/base revision/profile/model/recipe,
local account and binary identity. It is reusable only with the existing trusted
workspace reconciliation digest and the receipt's immediately preceding attempt,
is invalidated before execution, and is saved
again only after a coherent stopped result. It cannot grant a lease, replay an
assignment or choose another task's CLI history. The child cannot access the
parent's session records.

AGY output remains `stream-json`; one stdin JSON user event and EOF bound each
attempt. Only terminal usage is normalized. `cache_read_tokens` / `cached_tokens`
are aliases, not additive metrics, and cache-only observations are partial.
Cross-process resumed counters have no verified zero baseline, so they remain
unknown with `unverified_baseline` provenance instead of double-counting earlier
usage. Unsupported headless allowance stays **Not reported**, with no OAuth
polling or generation-based quota probe. Context reuse is an opportunity for
native cache hits, not a measured quota saving.

The local launcher has separate bounded SIGTERM → SIGKILL/reap cleanup on normal
and exceptional paths. A successful task requires both this cleanup and the
independent systemd cgroup stop proof. The source policy3 requires migration13
and coordinated admission/worker configuration; dated policy2 deployment records
do not establish that it is already enabled.

A root-managed supervisor launches a fixed namespace/privilege-drop wrapper.
The outer launcher needs namespace authority; it is not the agent process.
`unshare` establishes mount/PID isolation, then `setpriv` changes to the approved
signed-in UID/GID, clears groups and all capability sets, and sets
`no_new_privs` before executing the CLI. The CLI therefore runs unprivileged.
The transient unit uses a strict filesystem, control-group cleanup and a wall
deadline. Canonical repositories, database sockets/credentials, parent control
state and supervision sockets are hidden. Plan/review cannot write the worktree.
Implement remains separately opted in after actual isolation checks.

Lease expiry, a crash or uncertain stop enters `needs_reconcile`, retains the
workspace reservation and never automatically requeues. The separate trusted
reconciler verifies the supervision unit and descendants stopped, locks and
hashes the actual workspace, and issues a receipt bound to current task revision.
`ide.work.resume` requires that receipt; the next worker checks the same digest
under its lock before spawning. Quota/auth/permission blocks do not automatically
retry or swap agents. The user must review and explicitly resume with an admitted
profile. No browser boolean can assert process stop or workspace safety.

## Public plans and live progress

Gemini tasks publish an explicit public plan before work, then summaries of
observable milestones and blockers. A self-contained `report_progress.py` helper
writes immutable sequential JSON reports inside the already admitted attempt
scratch area. It receives no database credentials, attempt IDs or writer tokens.
The parent owns a bounded directory reader and injects a scoped progress callback
into the selected command runner. Pure validation stays outside provisioning.

```mermaid
sequenceDiagram
    participant A as Gemini CLI
    participant H as Scratch helper
    participant W as Supervising worker
    participant D as PostgreSQL
    participant P as Portal Rust model
    A->>H: plan(public steps), then progress(public milestone)
    H->>H: Atomic numbered JSON report
    W->>H: Read and validate bounded consecutive reports
    W->>D: report_progress(attempt token, ordinal, stage, summary)
    D->>D: Fence owner/lease; commit checkpoint; notify
    D-->>W: Idempotent receipt
    P->>D: Existing admitted work_events route through host/runner
    D-->>P: Whitelisted public progress only
    P->>P: Render plan and recent current-attempt milestones
    A-->>W: Final result
    W->>W: Confirm process scope stopped
    W->>D: Publish immutable result: awaiting_review
```

Migration12 adds a narrow worker-only `report_progress` function and report
identity constraints on existing checkpoint events. Report ordinal1 is `plan`;
2–128 are `progress`. Each summary is nonblank, at most4096 UTF-8 bytes, and
rejects control characters except newline/tab. Exact receipt replay is harmless,
even after the lease expires; new reports require the current attempt's active
owner/token/lease/deadline fences. Conflicting or skipped ordinals fail. Neither
reporting nor notifications changes task status, task revision or stop authority.
A transient lost acknowledgement retries the same report, never model execution.

The existing event reader optionally returns a typed `progress` object containing
only `attempt_id`, report `sequence`, `stage` and `summary`; it never forwards opaque
payloads, provider transcripts, tool arguments or private reasoning. The global
event sequence remains independent of the report ordinal and task revision. Rust
loads history for finished tasks, retains the plan plus the latest20 milestones,
filters other attempts and refreshes when new events arrive at unchanged revision.
The complete bounded history remains in PostgreSQL. Receipt dates, rather than
worker heartbeat times, identify agent updates.

An otherwise successful Gemini run requires a persisted public plan. This is a
reporting requirement, not an OS write gate or proof that the plan was followed.
Final publication still requires the coherent result and verified stopped scope;
acceptance remains explicit. Plan/review repository mounts stay read-only while
the allowed command helper writes scratch. Codex keeps its existing sandbox and
terminal reporting; its read-only inner sandbox has no admitted scratch-write
channel in this slice. Existing attempts retain their original instructions and
cannot acquire this reporting path while already running.

## Full results and uncertain acknowledgements

Result text is persisted in UTF-8-safe chunks (up to 16 KiB each, 1,024 chunks,
16 MiB total). Publication verifies contiguous chunks, byte count and SHA-256
manifest and makes them visible atomically. Staging chunks are unreadable. A
storage/framing bound produces an explicit failure rather than silently cutting
an otherwise successful reply.

`ide.work.result` uses a manifest-bound `<sha256>.<byte_offset>` cursor and page
sizes 4–16,384 bytes. Browser state holds one page and bounded cursor history,
not an unbounded concatenation. Selection/request/attempt/manifest guards reject
stale replies. Preview/page size never changes the persisted result.

Exact immutable publish/control receipt replay precedes state/CAS rejection;
a lost acknowledgement can be repaired without rerunning the model or changing
an accepted result. Parent-owned result spooling and reconciliation preserve
uncertain outcomes separately from normal retries. Review acceptance records
user approval; Git merge/push remains an independent action.

## Database fences

Migration [0009](../../src/resources/deploy/mission-control/sql/migrations/0009_coding_admission.sql)
remains unchanged. [0010](../../src/resources/deploy/mission-control/sql/migrations/0010_coding_execution_and_usage.sql)
extends tasks/events/control receipts and adds worker grants/readiness, attempts,
result chunks, reconciliation receipts, provider snapshots, private identity
bindings and metadata-refresh requests.

- `forge_agent` receives only the runner's required task/event/receipt/usage
  privileges, with no worker grant or private identity-table access.
- `forge_coding_worker` has no direct table/column access; it can only execute
  scoped `forge_coding_worker_api` functions. Administrator-owned grants bind
  `session_user` to owner/project/profile/mode.
- `forge_coding_reconciler` uses a separate connection and only the trusted
  expiry/reconciliation routines. Worker credentials cannot mint receipts.
- `forge_gpu_worker` has no coding/usage access, including inherited, column or
  PUBLIC privileges. Existing GPU/Mail ownership stays separate.

Security-definer routines fix `search_path = pg_catalog, pg_temp`, qualify
objects and revoke PUBLIC execution inside the migration transaction. Worker
claim/renew/checkpoint/chunk/publish calls verify attempt token, incarnation,
lease/deadline and appropriate state. Public resume never fabricates a worker
or reconciler proof.

## Usage, configuration and rollout

The [usage implementation](../proposals/forge-agent-usage.md) separates provider
allowance/account activity from Forge project job totals. Codex supports bounded
metadata-only account reads; Antigravity headless allowance is explicitly
`unsupported_headless`, while real per-job counters can still be recorded.
Refreshing metadata never submits a coding task or model turn.

Native Work and Usage grants and runner `FORGE_RUNNER_WORK_CONFIG` /
`FORGE_RUNNER_USAGE_CONFIG` are independently configured. Worker configuration
pins approved projects, signed account, binaries, models, policy, separate DB
roles and optional usage credentials. Nothing auto-enables from the presence of
a UI link or an installed CLI.

See the [runner guide](../../src/resources/deploy/mission-control/agent-runner/README.md),
[host guide](../../src/rust/applications/forge-portal-web/HOST.md),
[worker](../../src/resources/deploy/mission-control/agent-runner/work_worker.py),
[executor](../../src/resources/deploy/mission-control/agent-runner/work_executor.py) and
[current implementation reference](../design/implementation-status.md).
Source tests, disposable PostgreSQL checks, real process isolation, authenticated
metadata probes, end-to-end CLI result checks and a production activation record
are distinct evidence. The documentation update does not substitute for those
release checks or assert a live deployment.
