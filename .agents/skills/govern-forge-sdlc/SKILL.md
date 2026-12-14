---
name: govern-forge-sdlc
description: Govern Forge work transitions across the four-stage SDLC using the five append-only stage facts, TransitionBlockDecision rules, Two-Evidence Merge Law, and stage failure continuations. Use when evaluating merge/promotion readiness, recording blocks, or coordinating post-failure recovery.
---

# Govern Forge SDLC

Read [Forge Way](../forge-way/SKILL.md), [AGENTS.md](../../../AGENTS.md#2-four-stage-sdlc), [CI Pipeline](../../../docs/architecture/ci-pipeline.md), and [Release Procedure](../../../docs/architecture/release-procedure.md). Every promotion is decided by mechanical, schema-valid evidence bound to an exact `candidate_tree_sha`, never by informal consensus or stale runs.

## Keep WorkState and the five stage facts distinct (GOV-03)

`WorkState` (`queued`, `in_progress`, `stage1_verify`, `stage2_main`, `stage3_rc`, `stage4_qa`, `done`) tracks current pipeline position. The five `forge_kernel.stage_facts` rows are strictly append-only (`UPDATE`, `DELETE`, and `TRUNCATE` are rejected with SQLSTATE `42501`) and record immutable historical proof for `(owner_id, project_alias, candidate_tree_sha, stage_fact)`:

| Stage transition | Required verification | Recorded stage fact | Failure continuation |
| --- | --- | --- | --- |
| 1. `feature` → `main` | **Two-Evidence Merge Law**: passing unit test run + passing in-memory component test report for exact `candidate_tree_sha`, active `policy_version`, and trusted verifier. Zero DB, zero NATS. Static guards (`boot-check`, `check-deps`, `check-reachability`, `check-credential-parity`, `validate-requirement`, `validate-comprehension`) run inside Stage-1 suites. | `merged` | Reject merge; fix on owning feature branch. |
| 2. `main` → `main_verified` | Cross-crate `forge-scene` sagas with embedded NATS and disposable PG16 seeded strictly through production registrars (`FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`). | `main_embedded_passed` | Apply `TreeExactRevertCommit` and record Order-2 defect in `FORGE_DEFECTS`. |
| 3. `main_verified` → `rc` | `forge-rc-smoke` over real network, PostgreSQL 16, NATS JetStream, K3s Helm charts, admission policies, credentials, and mounts. | `rc_passed` | CAS-reset `rc`, emit `forge.guardian.main.excise`, and record Order-3 defect. |
| 4. `rc` → `release` → `/owned/latest` → `qa_verified` | Protected release promoter activates `/owned/latest` (`deployed` recorded while item stays in `stage4_qa`), then live canary/smoke and all 28 ordered `make ui-qa` browser groups run. | `deployed`, then `qa_passed` | Roll back to `/owned/previous`, confirm restored version, record Order-4 defect + `DefectRca`, and enqueue `QaRepairIntake`. |

A work item advances to `done` (`terminal_outcome = 'completed'`) **only** after both `deployed` and `qa_passed` are recorded for its `candidate_tree_sha` and zero open block decisions remain.

## Enforce TransitionBlockDecision authority (GOV-02)

- **Only a persisted decision blocks a transition**: Write a `forge_kernel.transition_block_decisions` row with `transition`, `from_state`, `to_state`, `block_kind`, `rule_id`, `policy_version`, `evidence_ref`, and `resolution`. Conversational holds carry zero authority.
- **Closed `block_kind` set**: `unmet_dependency`, `stage_failure`, or `authorization_gate`. Opening a block decision never mutates `work_state`; `authorization_wait` is **never** a `WorkState`.
- **Keep unrelated ready nodes moving**: Evaluate dependencies and file overlaps against their required stage facts. If a policy rule is undefined, emit `policy_configuration_gap` and do not stall unrelated queue work.
- **Close blocks explicitly**: Resolve decisions by setting `resolved_at`, `resolved_by`, and updated `resolution` so gate-wait dwell intervals (`COALESCE(resolved_at, clock_timestamp()) - blocked_at`) remain exact.

## Treat failure as an event, not a stop

- Route stage failures into their planned continuation (see [Reconcile Forge Sagas](../reconcile-forge-sagas/SKILL.md)).
- For Stage-4 QA failures, persist a validated `DefectRca` linked to the `stage4_qa` `stage_failure` `TransitionBlockDecision` and enqueue `QaRepairIntake`. The repair starts fresh at `queued` and must earn its own `merged`, `main_embedded_passed`, and `rc_passed` facts—never depend on the failed candidate's `qa_passed`.
- Avoid governance defects: `GOV-01` (gate or authority bypass), `GOV-02` (fence or custody violation), and `GOV-03` (state and stage-fact conflation).
- Verify all claims with [Verification Before Completion](../verification-before-completion/SKILL.md) and monitor delivery health with [Analyze Forge Flow and Escapes](../analyze-forge-flow-and-escapes/SKILL.md).
