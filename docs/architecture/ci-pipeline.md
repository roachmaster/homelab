# CI pipeline: branch and main

Follow the [persistent agent branch and cache rules](../../AGENTS.md) for every profile
and configured alias: one permanent `feature/<agent>`, no agent-created per-task
branches, rebase onto current main before authorized pushes, incremental pushes
after green tests, and agent-managed local caches. Native workers cannot commit
or push; Plan/review remain read-only. Older `forge/agent/*` defaults below are
compatibility bindings requiring receipt-preserving reconciliation before author
work. The named **legacy machinery-owned publication exception** retains
`forge/task-<publication-id>` in `work_publication_clients.py:branch_name()` for
explicit ephemeral policy, legacy identities or missing persistent resolution.
Preserve frozen receipts; this documentation grants no new permissions.

**Current source/operation note — 26 November 2026:** consolidated source under
[PR29](https://github.com/roachmaster/homelab/pull/29) includes the explicit
v1/v2 contracts below and the event-scoped v3 implementation in
`work_ci_contract.py` / `work_ci_phases.py` (`forge-sdlc-jenkins-v3`).
Persistent per-agent branch and
correlation-stage state uses additive migration **0041**, not the already-applied
0039 terminal-retry settlement migration. Browser source is ABI16.

The live database reports schema40. The API/event runner is stopped/disabled;
publication/external-delivery workers and Jenkins are active. This documentation
pass did not re-audit installed verifier bytes, the selected private CI profile
or fresh build receipts. The old v1/helper observation and timing figures below
are **22–23 November history**, not a statement that only v1 runs today.
See the [current checkpoint](../design/implementation-status.md).

The intended split remains branch in-memory checks, then database/browser and
other service-backed verification in main scope on the trusted observed merged
commit. Keep selected profile, ordered phase plan, source manifest and genuine
receipt bound together. Local disposable-database and emitter checks supplement
integration evidence; they do not manufacture main/browser coverage. PR29 still
needs explicit source-fingerprint qualification and actual-browser acceptance.

The imports/layers checks are wired into `make ci`. `forge-llama` and the demo
crates are retired; `forge-kernel` was renamed to `forge-system` and later removed, with `disk` and `node` living in `forge-clients`. The `forge-template`
check-only cut remains a proposal.

## 1. The spec

Leonardo's pipeline, in his words (2026-11-22):

> fmt done first. Then we want to run the imports pub use commands check.
> To make sure we are calling the correct in scope structs and instances
> etc. then we compile. We run unit test and components tests. Then the
> in memory integration tests. Then we submit to the next level stage.
> ... If unit test component or any other in memory test pass it gets
> merged into main. Any out of memory test like the headless browser
> testing any db test or nats test etc [occurs] only on main branch
> pipeline build.

Working rules that go with it:

- Agents **can** build and test locally; each agent manages their own
  local cache.
- Trunk-based development: each agent creates **one** feature branch and
  never changes it, always rebasing with main before pushing. In source
  (`branch_policy = "persistent-agent-v1"`, migration `0041`), each admitted
  legacy compatibility profile defaults to `forge/agent/<profile-slug>` with exclusive
  active-workflow reservation in `forge_agent.agent_branch_state`, compare-and-swap
  pushes, and correlation-scoped Jenkins CI/CD stage/console/test inspection in
  the portal (ABI 16). Live activation remains a separate authorized step.
- A branch merges when its in-memory stages pass. Out-of-memory tests
  never gate a branch.

### CI/CD acceptance features

The pipeline acceptance specification defines the evidence required to advance
at each gate and the outcome when that evidence is missing or invalid.

- [MCP task submission](../../src/rust/control-plane/forge-mcp/src/db/features/task_submission.feature) covers caller admission, correlated queue receipts, and idempotent retry at the saga entry point.
- [Plan review](../../src/rust/authoring/forge-scene/features/forge_pipeline_plan_review.feature) defines the brief, the record for each requested redo, and how reviewers evaluate compromises.
- [Agent proxy](../../src/rust/authoring/forge-scene/features/forge_pipeline_agent_proxy.feature) owns the assigned PostgreSQL events, persistent workspace, and feature CI for one agent.
- [Agent handoff](../../src/rust/authoring/forge-scene/features/forge_pipeline_agent_handoff.feature) lets idle, eligible agents claim released work without sharing branches or volumes.
- [Branch verification](../../src/rust/authoring/forge-scene/features/forge_pipeline_branch_verification.feature) qualifies a reviewed candidate commit for merge.
- [Main merge lock](../../src/rust/authoring/forge-scene/features/forge_pipeline_main_merge_lock.feature) serializes approved merges and notifies agents to sync after main changes.
- [Workspace sync](../../src/rust/authoring/forge-scene/features/forge_pipeline_workspace_sync.feature) specifies the overall flow. Matching scenario IDs pair the [PostgreSQL saga](../../src/rust/runtime/forge-postgres/features/workspace_sync.feature) with the [JetStream saga](../../src/rust/runtime/forge-work/features/workspace_sync.feature) and the [agent proxy saga](../../src/rust/runtime/forge-work/worker/features/workspace_sync.feature). The [merge preview scenarios](../../src/rust/authoring/forge-scene/features/forge_workspace_merge_preview.feature) exercise Forge’s Git scanner.
- [Main verification](../../src/rust/authoring/forge-scene/features/forge_pipeline_main_verification.feature) qualifies the exact merged source for release.
- [Main recovery](../../src/rust/authoring/forge-scene/features/forge_pipeline_main_recovery.feature) holds merges after a failed main test and prioritizes the repair.
- [Dead-letter queue](../../src/rust/authoring/forge-scene/features/forge_pipeline_dead_letter.feature) preserves terminal failures and supports authorized replay.
- [Release branch](../../src/rust/authoring/forge-scene/features/forge_pipeline_release_branch.feature) promotes the verified delta and triggers K3s deployment.
- [Artifact distribution](../../src/rust/authoring/forge-scene/features/forge_pipeline_artifact_distribution.feature) publishes release binaries to the global PVC and delivers them to service PVCs.
- [K3s promotion](../../src/rust/authoring/forge-scene/features/forge_pipeline_k3s_promotion.feature) defines when a verified artifact can be applied and declared healthy.

Plan review sends one consolidated revision request per round and records
each blocker against the accepted brief. The planner can resolve a blocker
with a correction or an alternative that satisfies the same requirement.
Repeated disagreements receive independent review within the existing retry
budget.

Forge runs one logical K3s proxy microservice per agent. Its Git-tracked
declaration selects a released binary using the shared base image and
`FORGE_ROLE=agent-proxy`, with the agent identity configured separately. The
proxy claims that agent's work from the authenticated PostgreSQL event stream,
reconciles the PVC, runs branch CI, and records progress and verdicts in
PostgreSQL. A replacement resumes from those records and reuses the claim.
A passing candidate enters the reviewed merge workflow, which owns the
handoff to main verification.

Feature work belongs to the event and the proxy holds a renewable lease.
An agent that cannot continue can release its work through Forge, an
authorized caller can revoke ownership, and an expired lease is recovered
automatically. An idle, eligible agent can claim the same event and continue
from its durable checkpoint on its own branch and PVC. The handoff preserves
review history and retry budgets. An expired or revoked owner loses authority
to complete or publish the event.

A portable checkpoint contains the task's changes and progress independently
of the agent's claim. After an unexpected exit, a successor resumes from the
last completed checkpoint or reconstructs from the brief and retained evidence.

Each agent has one persistent feature branch and one dedicated Kubernetes
persistent volume claim for its checkout and compiled binary cache. Replacement
workers reuse their agent's claim. Branch verification requires zero compilation
errors, zero unit and component test failures, and **strictly more than 85
percent** line coverage. Use the candidate's own executable Rust workspace
lines and the branch test suites to measure coverage. Compare the unrounded
measurement to the threshold. The
[historical workspace baseline](code-specification-sheet.md#4-coverage) was
55.5 percent, so qualification requires a fresh measurement and coverage work
where the candidate falls short.

An approved pull request acquires the main merge lock when its turn arrives.
Forge sends a pending notice to the other agent proxies when it grants the
lock. After confirming the merge, Forge records the result and sends a durable
main-updated event. Each proxy can sync and recheck its own branch while the
queue waits. The lock stays held until the full main test matrix passes and
Forge durably records the passing receipt and release candidate.

Main compilation compares the confirmed merge with main immediately before
the merge. It recompiles changed crates and their transitive dependents.
A declared root crate change selects the full workspace. An incomplete
dependency graph triggers replanning, and a merge with no Rust build input
changes skips recompilation. This compilation policy preserves the required
main verification stages. The
[existing one-hop planner](../../src/rust/authoring/forge-scene/features/forge_repo_affected.feature)
has a narrower scope than the main build policy.

A complete main receipt includes the executed Playwright journeys and QA
assertions, PostgreSQL integration tests, and K3s smoke evidence. Forge runs the
deployment smoke against candidate binaries, assets, and tracked role
declarations in a disposable environment before promotion. It verifies role
startup, readiness, authenticated requests, PostgreSQL event delivery to the
agent proxy, and teardown. Each required suite must show executed tests and a
verdict. The browser QA harness checks are recorded separately from the
Playwright journeys.

Smoke also rehearses dependency transitions from supported running versions
and database schemas. Its receipt records the tested artifact manifest and
the inputs needed to reproduce the release build.

When a required main test fails, Forge preserves the merged change, opens a
high-priority repair task, and holds ordinary merges. Queued pull requests keep
their place while agents continue working on their own branches. The reviewed
repair linked to the active failure can merge after the branch gate and the
previously failing tests pass on the candidate integrated with current main.
Forge tells waiting owners at hold entry to expect a sync. Once the repair
merge is confirmed, the durable main-updated notice tells their proxies to
fetch and integrate current main and recheck their candidates while main
verification runs. The queue resumes after required post-merge checks pass and
Forge records the repaired release candidate. Each waiting pull request keeps
its position and must sync and pass its required checks before it can proceed.

When a repair is dead-lettered, Forge schedules a linked high-priority repair
if a different approach is available within the active failure's budget.
If recovery stalls, the hold stays visible and new evidence or eligible
capacity can trigger a bounded follow-up.

The release candidate covers the verified delta from the current release branch
to passing main. The release branch's only check is for merge conflicts.
Forge fast-forwards along verified main history and reuses the passing main
receipt for test evidence. All fixes enter through main. If the release branch
moves while promotion is pending, Forge reconciles the remaining delta.
Unexpected divergence enters recovery with the existing history intact.
The confirmed branch update triggers Forge to build the release binaries and
publish the versioned bundle to the global release PVC. Forge emits a durable
release-ready event after the complete bundle is available. Each microservice
copies the artifact for its declared role from the shared claim into its own
PVC. The shared base image uses that local copy, and Forge confirms the
running version after readiness and service health checks. Promotion,
publication, and deployment run independently of the main merge lock.

Only a bundle matching the smoke-tested artifacts can be published as ready.
Discovery follows release-branch promotion order when builds finish out of
order. During rollout, roles advance in a compatible order. A failed activation
keeps the last healthy version serving or restores it for an in-place restart
that supports the previous version against the current data.

Git SHAs and artifact checksums are evidence for tracing and validating attempts.
A mismatch triggers reconciliation within the existing event. Forge refreshes
the candidate, replaces stale evidence, or restages the artifact as needed.
Deterministic repairs run automatically. Conflicts that require judgment go
to an authorized agent on the assigned feature branch, followed by review and
verification. A failed required check records a failed verdict for that attempt.
A non-retryable failure or an exhausted retry budget moves the work to a
PostgreSQL-backed dead-letter queue. Forge records the terminal result and
releases the active slot in the same transaction. Authorized callers can
inspect the recorded evidence and replay repaired work through Forge. A replay
creates a linked event and preserves the original failure. Queue progress
requires no operator input.

These acceptance scenarios describe the intended end-to-end contract. Existing
executable component coverage includes [CI verdicts](../../src/rust/authoring/forge-scene/features/forge_ci_service.feature),
[post-merge recovery](../../src/rust/authoring/forge-scene/features/post_merge_recovery.feature),
and [Helm preflight and smoke checks](../../src/rust/authoring/forge-scene/features/forge_k8s_helm.feature).

## 2. Historical measured state (2026-11-22)

At that checkpoint, `make ci` used **11 cargo configurations**: 1 all-features workspace
pass (build, check, lint, test, test-release, doc — the only place
doc/release tests run) plus 10 minimal no-default-features
profiles. Totals: 12 test runs, 9 Clippy runs, then `ui-check` and
`ui-qa-check` (harness tests only; the real `make ui-qa` is a separate
gate). Measured cost (Jenkins qualification 2026-11-21):
**20m25s cold / 5m30s warm** for `make ci`; the total Jenkins run was
36m28s cold. Warm cost is dominated by the first compile, not by the
number of test runs — cutting combinations saves little warm time.

At that measured checkpoint, both CI systems violated the spec:

- **Jenkins** (`src/resources/deploy/mission-control/jenkins/verify-candidate.py`):
  CHECKS is exactly three, all run pre-merge on candidates: `make ci`,
  `make ui-qa` (headless Chrome — out of memory), and the agent-runner
  Python unittests.
- **GitHub** (`.github/workflows/rust.yml`): runs on push to
  main/validation **and every PR**; installs PostgreSQL 16 and runs the
  DB-backed Python suites pre-merge.
- **GitHub** (`.github/workflows/ide-ui-browser.yml`): triggers on push
  to main/validation **and every PR** ("Backend/docs-only agent PRs also
  require the real-browser check") — real browser QA pre-merge.

## 3. The imports / pub use check

`src/rust/scripts/check_imports.py`, built on the pure-Python Rust AST
(`rust_ast.py`). It runs before compile, so it cannot use cargo or any
compiled helper. Wired into `make ci` directly after `fmt-check`
(`make check-imports` runs it standalone).

Rules:

| Rule | What it checks | Level |
|------|----------------|-------|
| R1 | every import resolves to a real module or item in the workspace (std and third-party crates are unverifiable here and skipped); re-export chains, globs, `self`, `super`, `#[macro_export]` macros and macro-generated items (first-argument heuristic) all resolve | error |
| R2 | every import respects visibility: private, `pub(crate)`, `pub(super)`, `pub(in path)` | error |
| R3 | a `lib.rs` holds only `mod` declarations and `use` statements (the formalization rule) | error |
| R4 | a `pub` item is reachable from its crate root through public modules or `pub use` re-exports | warn |
| R5 | no two bindings share a name in one namespace in one module (cfg-alternatives exempt) | error |
| R6 | a `pub use` does not widen visibility (no re-exporting a non-`pub` item as `pub`) | error |
| R7 | every `mod` declaration has a file behind it (warn when cfg-gated) | error |
| R8 | every `.rs` file is in some module tree (no orphan files) | warn |

Findings on the current tree at wiring time: **0 errors, 0 warnings**.
One real finding was fixed on the way in: `MAX_RENDERED_HTML_BYTES`
in `forge-ide-ui` was `pub` in a private module and used only inside
its own file; it is now `pub(crate)`. The check also established that
`forge-ide-web-host/src/design/` is not dead code — it is compiled by
that crate's `build.rs` via `#[path]`, which is why module assignment
follows `mod` declarations instead of file layout.

## 4. Test tiers

The spec names three in-memory tiers: unit, component, integration.
The workspace does not separate them by binary today — unit tests
(inline `#[cfg(test)]` modules), component tests (sibling
`*_component_tests.rs`, through the port) and contract/BDD tests all
live in the lib test binary, so `cargo test` runs them as one lump.

Judgment call (Leonardo's spec does not dictate the mechanism): split by
cargo target, not by test name. Name filtering is fragile; the target
split is structural.

- **Unit + component**: `cargo test --lib`. Both tiers live in the lib
  test binary and both are in-memory; they run together, fast.
- **In-memory integration**: `cargo test --tests` (the `tests/*.rs`
  contract suites) plus `cargo test --doc` (doctests). Both are
  in-memory.
- **Out of memory** (main pipeline only): `make ui-qa` (headless
  Chrome), the Python suites that need a live database, and any future
  NATS tests. No Rust test in the workspace needs a database, a browser,
  or a network service today; the Python suites need a live-DB audit to
  classify each file (open item, section 7).

## 5. The rationalized matrix

### Branch pipeline (`make ci`, gates the merge)

| Stage | Command | Notes |
|-------|---------|-------|
| 0 | Python unittest discovery on `src/rust/scripts/tests` | fast, no cargo |
| 1 | `make fmt-check` | whole workspace |
| 2 | `make check-imports` | section 3 |
| 3 | `make check-deps` | manifest DAG / feature guard |
| 4 | all-features pass: build, check, lint, test, test-release, doc | the one full pass |
| 5 | minimal profiles (10 test + lint, 1 test-only) | section 6 |
| 6 | `make ui-check`, `make ui-qa-check` | harness tests, in-memory |

### Main pipeline build (`make ci-main`, post-merge only)

`make ci` (re-run on main: cheap warm, catches rebase drift) plus:

- `make ui-qa` — the real headless-browser gate.
- The Python suites that need a live database (agent-runner,
  agent-driver, test_services, studio — pending the audit in section 7).
- Any future NATS tests.

## 6. The minimal-profile cut

Nine minimal profiles stay as test runs because they guard real
cfg-gated code the all-features run never exercises with the feature
off: `forge-terminal` bare/jobs/disk (55 `cfg(feature)` sites),
`forge-local` bare (97), `forge-clients` node-only, `forge-ide`
bare/remote, `forge-remote-https` bare, `forge-ide-web` bare.

One combination downgrades to `check` (compile-only):

- `forge-template` bare — its `cli` feature is an empty marker; the
  binary is already built in the all-features run.

Per-combination wall time was **not** measured, so no minutes-saved
figure is claimed. A trial run of the reduced target is needed before
cutting (open item, section 7). The cut is a proposal in this doc, not
yet applied to the Makefile.

Decided 2026-11-22: the demo crates and `forge-llama` left the
workspace outright (crate-dependency-tree.md section 9), which removed
all three demo combinations and the llama build from every
configuration. The remaining cut is the single `forge-template` bare
combination above.

## 7. Versioned execution and accounting

`work_ci_contract.py` is the pure typed worker contract. Its factory validates
an explicit profile before creating a scope plan. The root-owned standalone
verifier mirrors the closed command declarations; it never imports candidate
Python to select privileged policy. The producer and both consumers are tested
together against actual supervisor request/result records.

| Profile/scope | Exact execution rows, in order | Logical hosted checks |
|---|---|---|
| v1, every scope | `make ci`; `make ui-qa`; agent-runner unittest discovery | `check`, `real-browser`, `pr-fast-gate` |
| v2 branch/detached | `make ci-preflight`; `make ci`; `python3 -B src/resources/deploy/mission-control/backend-suites.py --scope branch` | `source-preflight`, `check`, `in-memory-backend` |
| v2 main | `make ci-verified`; `make ui-qa`; `python3 -B src/resources/deploy/mission-control/backend-suites.py --scope main` | `check`, `real-browser`, `backend-suites` |

The executable paths in protected records are `/usr/bin/make` and
`/usr/bin/python3`. Each scope produces three real command records. This keeps
historical SQL repair envelopes compatible without inventing a browser pass or
a synthetic third command. Main scope requires the candidate to equal the
trusted observed main revision; a pre-merge branch cannot claim a main proof.

`make ci-preflight` runs the fast source/profile/Python boundaries, including
M27 fingerprints and the tiny real delivery/cache E2E, before workspace
compilation. `make ci-verified` runs preflight then `make ci` sequentially.
`make ci-main` runs that target, real browser QA, then all four backend suites.
The main runner rejects disabled PostgreSQL, failures, errors, empty suites and
any skipped test. Main browser QA prepares its real agent/host fixtures.

Branch mode explicitly disables disposable PostgreSQL and records browser and
database coverage as `not_run`. Only skips identified as the declared
PostgreSQL fixture exclusions are allowed there; unexpected skips or zero
executed tests fail. This branch proof is not a full-main proof. Its hosted
names contain no `real-browser` result.

### Explicit bootstrap and immutable identities

Old delivery/publication configurations default to v1. New installations
render v2; `setup-ci.py --native-only` inherits its installed profile unless
`--verification-profile forge-sdlc-jenkins-v2` is explicitly supplied. No
installer, live configuration, job or service is changed by this source fix.

V2 publication configuration explicitly freezes
`jenkins_verification_profile`, `jenkins_verification_scope`, the exact
`checks` vectors and the exact `required_hosted_checks` tuples from the
selected plan. Its separate delivery config must select the same
`verification_profile`. The workflow's frozen repair policy must name that
scope's logical checks as well. An old workflow requiring the old three names
cannot silently become a branch-fast workflow after a config switch.

V1 request/result version, gate hash inputs, transport digest and native action
namespace remain compatible. V2 has distinct request/result and native-binding
versions. Its gate digest additionally binds the actual branch scope and exact
scoped commands. Coverage metadata must match the selected plan. Missing,
extra, reordered, cross-profile or cross-scope command records fail closed.
Inactive historical v1 cleanup evidence remains readable under a replacement
transport, without rewriting history or authorizing an active v2 replay.

New consumed policy files (the backend runner, shared contract and changed
provider/configuration paths) are protected inputs for v2. Both profiles protect the new shared authority file; it is absent from
historical trees, so their v1 source maps remain identical. Other added source
paths remain v2-specific. The compiler compatibility identity includes the complete
v2 execution graph, while storage and gate records retain their own validated
branch scopes; cache reuse cannot upgrade branch coverage into main coverage.

### Source and runtime separation

Any rollout must qualify and install the matching verifier,
profile and worker configuration together. The [coordinator-owned post-merge
flow](forge-post-merge-verification.md) composes a confirmed merge into a durable,
main-scoped request in source. PostgreSQL records the successor atomically with
the merge receipt; an injected worker in the existing publication process
checkpoints and reconciles the same Jenkins action across restarts. It binds the
actual merged commit/tree, requires the complete v2 main contract and preserves
failed-main follow-up events separately from the completed merge. No service or
broker is added, and the source implementation does not activate live scheduling.
Migration28, matching provider configuration and verifier rollout remain separate.

The GitHub workflow files are separate source artifacts from the earlier
split. This change enables or submits no GitHub Actions workflow. Hosted
labels in v2 Jenkins configuration use `jenkins/<scope>` metadata rather than
pretending to be a GitHub browser job.

## 8. Open items

- Per-combination wall time (cold/warm) and a trial run of the reduced
  `make ci` before applying the section 6 cut.
- Classify remaining service/driver/studio cases before moving any into the
  branch stage. The current branch plan runs only declared agent-runner
  in-memory coverage; main runs all four suites.
- Reconcile the installed verifier/profile and protected rollout receipts against
  the integrated source. Qualify schema41 and matching branch/stage consumers as
  a coordinated rollout; this documentation does not activate them.
- The `forge-kernel` rename is done, and the later facade removal is done: `disk` and `node` live in `forge-clients`
  (crate-dependency-tree.md section 10). The `forge-llama` and
  demo-crate decisions are done too: both removed from the workspace.

### Protected broker and K3s smoke fixtures

The main backend suite renders the broker chart through Forge, starts a disposable
loopback `/usr/local/bin/nats-server` in a private directory, and checks that
two independently authorized workspace consumers can settle the same wakeup.
The protected runner supplies the qualified broker binary and Helm. The fixture
generates credentials, chooses a fresh port and reaps its own server.

The native runner image copies Helm and nats-server from digest-pinned images.
The broker runs in the candidate's isolated loopback network and uses a fresh store.

The separate K3s platform smoke uses a trusted test binary and disposable
cluster credentials outside the candidate network namespace. Its required mode
uses `FORGE_REQUIRE_K3S_SMOKE=1`, `FORGE_K8S_LIVE_SMOKE=1`,
`FORGE_SMOKE_KUBECONFIG`, `FORGE_SMOKE_CONTEXT`, `FORGE_SMOKE_IMAGE_DIGEST`,
the candidate supervisor's protected `FORGE_SMOKE_WORKSPACE_IMAGE_DIGEST`,
and a route from the protected runner to the newly created hello service
(`FORGE_HELLO_PROBE_HOST` and `FORGE_HELLO_PROBE_PORT`). The HTTP reply must
identify the same release as the rendered chart. Candidate qualification still
needs a protected artifact-bound smoke receipt from a trusted producer.

The native branch verifier uses the protected toolchain's matching LLVM tools
and cargo-llvm-cov 0.9.2 packaged by the Forge native CI image build. Each
branch or detached action gets a fresh instrumented target. After the tests
exit and the build UID is quiescent, a separate restricted reporter exports
workspace line totals. The verifier checks the tracked Rust paths, per-file
sums, source manifest and tool version. The protected result store retains
the LLVM JSON under `<action>.<digest>.coverage.json`. The receipt binds the
counts and exclusive threshold to the action, commit and tree. Native delivery
reads the protected result before a main write or a replayed merge acceptance.
The installed service needs a qualified image, verifier and toolchain including
`llvm-tools-preview` before its first measurement.


The verifier includes the collector version, commands, prebuild runner and exclusive
threshold in the native policy digest. Its first instrumented compile uses a
no-op Cargo target runner to inventory executable objects. The next phase runs the
actual tests with fresh profiles. The supervisor checks object identities after UID
quiescence on both sides of export. The compact numerical receipt includes the
canonical scope manifest and the digest of the raw report. Requalifying the native
image requires its matching policy, verifier and child pins together. An old
ambiguous merge can still be observed and settled without issuing another write.
