# Forge engineering instructions

The active user request defines scope. Follow applicable parent and nested
instructions. Source architecture belongs in [the Rust workspace index](src/rust/README.md)
and its ten workspace guides; do not duplicate package inventories here.
Read [Forge Way](.agents/skills/forge-way/SKILL.md) before Forge engineering work.

Keep the repository root for the README, active work log, agent entry
instructions, and repository-level build configuration. Put retained test
results, completed-work reports, and checkpoint history in the
[agent archive](docs/reports/agent-archive/). Keep other documentation in its
own section of [docs](docs/README.md).

## 1. Ownership and authority

| Agent | Persistent branch |
| --- | --- |
| Codex | feature/codex |
| Gemini / Antigravity | feature/agy |
| Dot | feature/dot |
| Grok | feature/grok |
| Muse | feature/muse |

Configured aliases inherit their assigned branch. These branches establish Git
ownership. Any eligible idle worker can claim the next ready node from the
`forge_kernel` queue according to its declared dependencies, required stage
facts and `touched_files` fence. The claim binds scope and ownership before
editing or publishing. Native workers rely on the publisher for commits and
pushes. Preserve machinery-owned refs and receipt-bound identities.

Before editing, verify git status --short --branch and git branch --show-current.
Preserve unrelated changes, use isolated worktrees, and keep one writer per
worktree. Other branches are read-only. Fetch current refs and rebase onto
origin/main before authorized publication; resolve conflicts on the owning
branch, then rerun required checks. Push explicitly to the assigned branch
after green checks. No replacement task branches, force pushes, branch
deletion/rename or direct main pushes without new explicit user instruction.
If a receipt-bound job names a different branch, stop before editing or
publishing and record the mismatch against the claim. Preserve the frozen
worktree and receipts.

## 2. Four-stage SDLC

### Stage 1 feature approval

Use [Feature to Main](.agents/skills/feature-to-main/SKILL.md) to take a feature
from requirements and component design through BDD and Stage 1 evidence.

The **Two-Evidence Merge Law** sets the only criteria for approving a feature
to merge into `main`.

1. A passing **unit test run** for the exact candidate tree.
2. A passing **in-memory component test report** for that same candidate tree.

Both artifacts must match the current PR head's `candidate_tree_sha`, the
prescribed suites and execution profiles, the trusted verifier, and the active
`policy_version`. Required static guards run within the prescribed Stage 1
suites. Cross-crate integration, RC smoke, and live browser QA apply at their
later transitions. Each stage evaluates its own versioned
`StageTransitionContract` against schema-valid evidence.

| Stage and transition | Verification ownership and evidence | Recorded facts | Failure continuation |
| --- | --- | --- | --- |
| 1. `feature` → `main` | Feature worker and `forge-ci` produce the passing unit test run and passing component test report with applicable guards inside their suites. Component tests drive production `PreparedGroup` / `Bridge` behavior over in-memory doubles. Zero DB and zero NATS. | `merged` | Reject the merge and fix the feature branch. |
| 2. `main` → `main_verified` | `forge-ci` and branch guardian: cross-crate `forge-scene` sagas with embedded NATS and disposable PostgreSQL 16 seeded via production registrars. Set `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`. Bind the report to the main commit and tree. | `main_embedded_passed` | Apply `TreeExactRevertCommit` and record an Order-2 defect in `FORGE_DEFECTS`. |
| 3. `main_verified` → `rc` | Branch guardian and `forge-rc-smoke`: test the installed candidate over the network with real PostgreSQL 16 and NATS JetStream in a controlled test environment. Exercise K3s Helm charts, applicable IaC, admission policies, credentials, and mounts. See [RC test environment](docs/architecture/ci-pipeline.md#rc-test-environment). | `rc_passed` | CAS-reset `rc`, emit `forge.guardian.main.excise`, and record an Order-3 defect. |
| 4. `rc` → `release` → `/owned/latest` → `qa_verified` | Protected release promoter, publisher and orchestrator: deploy the qualified revision, verify artifact placement and rollout events, then run live canary/smoke and all 28 ordered `make ui-qa` browser groups. See [Post-release verification](docs/architecture/release-procedure.md#post-release-verification). | `deployed` on the rollout receipt, then `qa_passed` on green live QA | Roll back to `/owned/previous` and record an Order-4 defect. |

Stage facts and their evidence pointers are append-only. Each downstream
promotion requires its own mechanical evidence. New findings go to
`FORGE_DEFECTS` with the affected tree and discovery source. Link corrective
work to the original receipt and keep completed DAG edges satisfied.

A transition can block only on a persisted `TransitionBlockDecision` with
`transition`, `rule_id`, `policy_version`, `evidence_ref`, and the exact
`resolution`. Evaluate declared dependencies and file overlaps against
their required stage facts. Unrelated ready nodes keep moving. Undefined
rules emit `policy_configuration_gap` and queue execution continues.
Conversational holds carry no authority (GOV-02).

Use the relevant skills in `.agents/skills` for engineering procedures.
Use [Write Forge Main Tests](.agents/skills/write-forge-main-tests/SKILL.md)
for in-process contract scenarios and cross-component Stage 2 verification.
Each main-level service-to-service scenario covers one directed service edge
and uses fixtures for participants outside that pair.

| Activity | Required work and evidence |
| --- | --- |
| Requirements | Identify actor, capability, preconditions, inputs, outputs, invariants, limits, failure/recovery behavior and observable acceptance criteria. Trace existing requirements and source; record gaps and ambiguities instead of inventing behavior. |
| Design | Identify owning workspace, typed ports, state transitions, authority, data ownership and failure continuations. Review dependency direction and affected consumers. Use [Wire Forge Providers](.agents/skills/wire-forge-providers/SKILL.md) and [Design Package Boundaries](.agents/skills/design-package-boundaries/SKILL.md). |
| Implementation | Work in bounded slices. Preserve approved contracts and implement the real capability and explicit adapters. Check the diff and affected call sites for contract conformance. |
| Verification | Unit tests for pure logic; component tests for registration, factory and port behavior; in-memory sagas for ordered transitions and integration checks in the stage that owns the environment. Use [Write Forge BDD Tests](.agents/skills/write-forge-bdd-tests/SKILL.md) and [Improve Forge Coverage](.agents/skills/improve-forge-coverage/SKILL.md). |
| Delivery | Run applicable required gates on exact candidate; inspect evidence and remote revision. Use [Verification Before Completion](.agents/skills/verification-before-completion/SKILL.md). Merge, release and deployment are separate authorized actions. |

Do not silently weaken acceptance criteria, bypass gates, fabricate receipts
or substitute a test double for real integration evidence. A defect must be
traced to its originating stage: missing/ambiguous requirement, incorrect
interpretation, design gap, implementation defect, inadequate test or
delivery/configuration failure. Record evidence and uncertainty; correct
the owning artifact and add a meaningful regression within authorized scope.
Use [Diagnosing Bugs](.agents/skills/diagnosing-bugs/SKILL.md) and
[Replicate Incidents as Sagas](.agents/skills/replicate-incidents-as-sagas/SKILL.md)
where applicable. Do not rewrite an approved requirement to excuse a defect.

## 3. Forge invariants

- Keep forge-core std-only and transport-neutral. Consumer-owned typed
  requests, responses, errors and ports; no generic JSON escape hatch in core.
- Express context before effects: validate config, stage effect-free
  registrars, freeze, create selected instances, inject ready ports or
  scoped providers. No global service lookup. Pure values/reducers and
  contract-only crates need no empty registrar.
- Tasks own computation and orchestration; IoClient adapters execute prepared
  requests. Preserve admission before effects, owner/target/session/revision/
  correlation identity, bounds, cancellation, cleanup and durable fences.
- Use deterministic repository tools for pins, conflicts, merges and gates;
  agents judge evidence rather than improvise around controls.
- Target K3s for new microservices: runtime Helm chart, FORGE_ROLE, reviewed
  pinned binary, declared storage and bounded logs. No deployment authority
  follows from source changes.
- UI changes use typed Rust/YAML declarations, not hand-edited generated
  assets or raw application markup/scripts/styles. Read
  [Design Modern UI](.agents/skills/design-modern-ui/SKILL.md),
  [Design Forge UI](.agents/skills/design-forge-ui/SKILL.md) and
  [Test Forge UI](.agents/skills/test-forge-ui/SKILL.md).
  Active Portal navigation is Agents, Workbench, Home and Design. Chat is
  inactive and Mail was replaced by Agents; preserve history and inert
  legacy drafts/identities/hints. Legacy Chat links resolve to Agents
  without Chat I/O. Restore either only on explicit request.

## 4. Build and evidence

Follow the [Homelab test strategies](README.md#test-strategies) when writing
or reviewing component tests. Drive the public typed entry point in process
and use injected in-memory `IoClient` fixtures at the outbound ports.
Assert the public result and observable effects with black-box BDD scenarios.

Use the root Makefile and [peer workspace index](src/rust/README.md).
There is no root Cargo workspace at src/rust. Select the owning manifest
or Make SET/PACKAGE; inspect actual feature and gate requirements.
Use the provisioned task-specific build cache outside source; on Mission
Control use /mnt/data/homelab-build. Preserve other agents' caches.
Check the installed toolchain. Run focused checks within their SDLC stage.
Use disposable socket-only PostgreSQL for Stage-2 runner SQL tests. UI
acceptance includes actual WASM and browser checks where applicable. Do not
hard-code historical test counts or toolchain versions.

Report exact revision, commands, results, failures, skips and unrun checks.
Reuse evidence only for verified identical artifacts. Documentation-only
changes need link/configuration/discovery and scope checks, not invented
runtime passes. Source support, tested behavior, protected receipts and
live deployment are distinct evidence.

## 5. Queue execution and safety

Use the claimed queue record for the brief, authorized scope, and identity.
For connected agents, use MCP get_task to read the brief and consult
assignment/metadata sections on demand. Record the task UUID, next action or
blocker, and concise outcome. Sandboxed workers use admitted artifacts.
Keep logs and receipts out of routine messages.

Checkpoint before expensive checks and after coherent changes. On genuine
quota stop, preserve stopped-source evidence and the frozen workflow authority.
Only explicitly configured AGY backup models may be selected after
reconciliation. No paid fallback, account polling or retry loops.
Before claiming all work published, inspect accepted task workspaces and
relevant branches. Preserve receipt-bound snapshots in separate worktrees.

Keep credentials, OAuth files, keys, private messages, model weights,
production databases and unrelated/retired repositories out of context
packets and reports. Preserve SSH and Cloudflare access. Use verified
mount/SSH instructions for authorized GPU work. Do not install container
runtimes as setup. Use current official documentation or Context7 for
external APIs; never send private source or credentials to documentation
services. Record unavailable tools rather than inventing APIs.

Task records and agent configuration do not grant new publication,
deployment or paid-credit authority. Capture reusable verified lessons in
the owning skill, contract or regression test.
