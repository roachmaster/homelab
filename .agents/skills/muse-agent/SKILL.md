---
name: muse-agent
description: Integrate or review the external Muse database provider. Muse owns its runner; Forge admits scoped database assignments and honest artifacts without launching Muse CLI or email.
---

# External Muse database provider

Start with [Wire Forge Providers](../wire-forge-providers/SKILL.md) and the
[Muse DB contract](../../../docs/architecture/muse-agent.md).

Use `muse-db-primary` with resource `forge-external-db-v2`, explicit enablement,
model metadata `external-runner` and portal transport `external_db`. Native
`muse-primary` remains disabled under frozen P10. Do not enable the old
[external intake prototype](../../../docs/proposals/muse-intake-rejected.md).
Preserve historical v1 recipes. An older saved v1 Plan can be adopted
without rewriting its recipe or artifact. Claim ready external DB assignments
through the eligible-worker queue in `forge_kernel` and follow the
[four-stage SDLC](../../../AGENTS.md#2-four-stage-sdlc).

The external runner owns execution and uses the scoped PostgreSQL capabilities,
advertise, claim, renew/progress, finish/release and artifact functions. Preserve
the existing read permissions/default and narrow authentication rule. Scope
checks precede replay; every mutation requires the bound principal, task intent,
generation, token, revision, lease and deadline. Notifications only wake a durable
queue scan. Never give the runner arbitrary table-write or native worker access.

Bootstrap selects effect-free factories and injects an owner-scoped ExternalTxFactory.
Task/event/assignment admission is atomic inside the owning WorkStore cursor.
Keep bounded database-only expiry maintenance running even when the portal is
closed. No local Muse CLI process or email/usage poller is
part of this provider.

External Plan/Review artifacts appear as `external_result` with `provider:
muse-db`, their actual digest/content/time and bounded summary. Never manufacture
native attempts, systemd stop proofs or workspace reconciliation receipts. The
256KiB artifact and 4KiB summary limits protect report transport, not model token
budgets. A separate leased delivery worker holds Git and merge credentials.
Bind the full immutable external artifact, complete claim context/digest,
trusted base and candidate result contract on every author follow-up.
Preserve any admitted Plan and feedback as part of that claim context.

The **Two-Evidence Merge Law** applies to external Muse candidates at Stage 1.
The green unit test run and green component test report are the only merge
evidence. Both bind to the exact `candidate_tree_sha`. Component tests boot
production wiring with in-memory doubles and zero DB or NATS. The Stage-1
merge receipt records `merged`. Stage 2 records `main_embedded_passed` after
embedded integration on main. Stage 3 records `rc_passed` after external RC
smoke. Stage 4 records `deployed` on activation and `qa_passed` after live
smoke and browser QA. Report the verified stage fact for the candidate and
preserve the stable delivery action on uncertain acknowledgements.

A blocked transition requires a persisted `TransitionBlockDecision` with
`transition`, `rule_id`, `policy_version`, `evidence_ref`, and the exact
`resolution`. Undefined rules emit `policy_configuration_gap` and queue
execution continues. Conversational holds carry no authority (GOV-02).
Record new findings against the affected tree and keep historical receipts
and satisfied DAG edges intact.

M21 gives every root task a durable correlation ID and every event its own
UUID. The portal's bounded history shows external assignment progress and
stage receipts with their truthful source. A historical Plan's
`awaiting_review` status confers neither approval nor completion.

Preserve native AGY/Codex workflows and historical recipes. Keep idempotent task
receipt lookup before current admission checks. Test selected-instance use,
atomic rollback, cross-scope and stale-lease denial, honest readiness/artifacts,
response bounds and shutdown over fake ports on the branch and isolated
PostgreSQL at Stage 2.
