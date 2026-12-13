# Forge engineering instructions

The active user request defines scope. Follow applicable parent and nested
instructions. Source architecture belongs in [the Rust workspace index](src/rust/README.md)
and its ten workspace guides; do not duplicate package inventories here.
Read [Forge Way](.agents/skills/forge-way/SKILL.md) before Forge engineering work.

## 1. Ownership and authority

| Agent | Persistent branch |
| --- | --- |
| Codex (primary orchestrator and delegated helpers) | feature/codex |
| Gemini / Antigravity | feature/agy |
| Dot | feature/dot |
| Grok | feature/grok |
| Muse | feature/muse |

Configured aliases inherit their assigned branch. An unassigned agent must
obtain an assignment before editing or publishing; a delegated helper uses
its orchestrator's assignment. Native workers rely on the publisher for
commits and pushes. Preserve machinery-owned refs and receipt-bound identities.

Before editing, verify git status --short --branch and git branch --show-current.
Preserve unrelated changes, use isolated worktrees, and keep one writer per
worktree. Other branches are read-only. Fetch current refs and rebase onto
origin/main before authorized publication; resolve conflicts on the owning
branch, then rerun required checks. Push explicitly to the assigned branch
after green checks. No replacement task branches, force pushes, branch
deletion/rename or direct main pushes without new explicit user instruction.
Main integration uses reviewed, CI-verified merge. If a receipt-bound job
names a different branch, stop before editing/publishing and report to Codex;
preserve the frozen worktree and receipts.

## 2. Required SDLC gates

Use the relevant skills in .agents/skills; they own detailed procedures.

| Stage | Required work and exit evidence |
| --- | --- |
| Requirements | Identify actor, capability, preconditions, inputs, outputs, invariants, limits, failure/recovery behavior and observable acceptance criteria. Trace existing requirements and source; record gaps and ambiguities instead of inventing behavior. |
| Design | Identify owning workspace, typed ports, state transitions, authority, data ownership and failure continuations. Review dependency direction and affected consumers. Use [Wire Forge Providers](.agents/skills/wire-forge-providers/SKILL.md) and [Design Package Boundaries](.agents/skills/design-package-boundaries/SKILL.md). |
| Implementation | Work in bounded slices. Preserve approved contracts; implement the real capability and explicit adapters. Review actual diff and all affected call sites. |
| Verification | Unit tests for pure logic; component tests for registration, factory and port behavior; in-memory end-to-end sagas for ordered transitions; real integration checks for external adapters. Use [Write Forge BDD Tests](.agents/skills/write-forge-bdd-tests/SKILL.md) and [Improve Forge Coverage](.agents/skills/improve-forge-coverage/SKILL.md). |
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

Use the root Makefile and [peer workspace index](src/rust/README.md).
There is no root Cargo workspace at src/rust. Select the owning manifest
or Make SET/PACKAGE; inspect actual feature and gate requirements.
Use the provisioned task-specific build cache outside source; on Mission
Control use /mnt/data/homelab-build. Preserve other agents' caches.
Check the installed toolchain. Use disposable socket-only PostgreSQL for
runner SQL tests, never production setup. Run focused checks and required
full gates; UI acceptance includes actual WASM and browser checks where
applicable. Do not hard-code historical test counts or toolchain versions.

Report exact revision, commands, results, failures, skips and unrun checks.
Reuse evidence only for verified identical artifacts. Documentation-only
changes need link/configuration/discovery and scope checks, not invented
runtime passes. Source support, tested behavior, protected receipts and
live deployment are distinct evidence.

## 5. Coordination and safety

Read the active portion of [AGENT_WORK.md](AGENT_WORK.md) at task start;
consult [history](AGENT_WORK_HISTORY.md) and incident records only as needed.
Do not treat historical checkpoints as current truth. For connected agents,
use MCP get_task for the brief, assignment/metadata sections on demand;
handoff task UUID, next action/blocker and concise outcome. Sandboxed
workers use admitted artifacts. Keep logs/receipts out of routine messages.

Antigravity is the preferred implementation worker while included quota is
available; Codex coordinates, reviews actual diffs and verifies delivery.
Delegate bounded work when useful. Checkpoint before expensive checks and
after coherent changes. On genuine quota stop, preserve stopped-source
evidence and hand off; only explicitly configured AGY backup models may
be selected by the coordinator after reconciliation. No paid fallback,
account polling or retry loops. Frozen workflow authority remains intact.
Before claiming all work published, inspect accepted task workspaces and
relevant branches; preserve receipt-bound snapshots in separate worktrees.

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
