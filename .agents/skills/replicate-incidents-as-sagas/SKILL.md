---
name: replicate-incidents-as-sagas
description: Use when a Forge failure has been lived — an escalation, a dead end, a cascade, a stale or broken state — and when building the end-to-end test pack. Every incident becomes an in-memory saga scenario that scripts the doubles to fail the way production failed, so the failure can never silently return.
---

# Replicate incidents as sagas

The end-to-end layer exists to replay reality. Happy-path scenarios prove
the composition works; incident scenarios prove it survives what has
actually happened. Because every IoClient boundary has an in-memory double
under `boot::memory`, issues and errors replicate with ease — if a failure
can happen in production, a double can be scripted to produce it on demand.

## From incident to scenario

1. **Name the incident plainly.** Date, workflow, what was observed: the
   stale-base 409, the revise that resumed a task no worker could resume,
   the release that failed a claimed task and cancelled its workflow's
   remaining tasks, the repair attempt that produced no source changes, the
   six tasks that hit needs_reconcile inside a minute, the terminal task
   whose projections never settled.
2. **Identify the stimulus and the doubles.** Which boundary produced the
   failure and how its double reproduces it. Script `forge-ci` to return a
   failed main report for the candidate, `branch-guardian` to reject a stale
   RC update, or `release-orchestrator` to report failed live smoke and
   acknowledge rollback. Other stimuli include identical candidate digests on
   retry, a live PID followed by stop proof, and a stale store revision.
3. **Assert the saga, not the error.** The scenario drives the real
   services through the expressed context and asserts the ordered
   `coding_events` stream, correlation continuity, revision progression,
   and the final state — including that the saga takes its planned
   reconciliation branch instead of stopping (see
   [Reconcile Forge Sagas](../reconcile-forge-sagas/SKILL.md)).
4. **Keep the scenario named by its incident**, so the suite reads as the
   system's memory of its own failures.

## Layer discipline

- Unit tests own the pure behaviors — the building blocks. Component tests
  own one crate's boundaries. Incident scenarios own only the cross-crate
  composition: handoffs, event order, convergence.
- Never re-assert parser, validator, or digest permutations already pinned
  below; an incident scenario that fails must point at the composition,
  because everything beneath it is already proven.
- A failure mode with no planned continuation gets a scenario that asserts
  the current behavior and a defect filed for the missing branch — the test
  documents the gap instead of hiding it.
- Reproduce embedded integration behavior in Stage 2 with disposable
  PostgreSQL 16 and embedded NATS. Reproduce external service and installed
  unit failures in Stage 3 against the prescribed RC environment.

## The harness

All scenarios share one in-memory event/task store assembled through the
crates' `boot::memory` registrations, frozen through the same Registry the
composition root uses. Build the happy-path harness first; every incident
scenario then costs only its scripted failure and its assertions.

## Verify

Report the incident, the scripted double behavior, the asserted event
stream, and whether the saga's continuation is a designed branch or a
documented gap with a defect filed.
