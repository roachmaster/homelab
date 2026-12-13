---
name: reconcile-forge-sagas
description: Use when a Forge workflow saga hits a failure — a failed CI stage, a reconcile trigger, a blocked or exhausted task, a drifted pull — or when designing how a saga continues after one. A failure is an event that triggers the next set of events in the saga, never a stop. Express a reconciliation plan up front and follow it.
---

# Reconcile Forge sagas

The heart of the Forge way (see [The Forge Way](../forge-way/SKILL.md)):
**we don't stop the process on a failure; the failure event triggers the
next set of events in the saga.** A saga that halts on its first failure was
designed with only a happy path. Design and operate the failure branches
with the same care.

## Express the reconciliation plan up front

For each saga, enumerate the failure events it can meet and the planned
continuation for each, before the failure ever happens:

- The triggering event and its cause (for example a `forge-ci` Stage-2
  verification failure, a lease expiry, a quota block, or a merge/tree
  mismatch).
- The reconciliation branch it enters: what state is inspected, what is
  preserved, what is retried, refreshed, or superseded.
- The budget that bounds the branch (attempts, episodes, one refresh per
  generation) and the event that returns the saga to its main flow.
- The terminal transition if the plan is exhausted: escalation, with the
  cause recorded and the full event history intact.

A continuation that is not written down does not exist. If a live failure
has no planned branch, that gap is a defect in the saga design — file it,
then handle the instance.

## Rules of the branch

1. **Preserve before you repair.** A manual change — a human edit the pull
   encounters — is never silently overwritten. Identify it, classify it,
   and reconcile the task's work around it.
2. **Bounded, never looping.** Every branch carries its budget in the event
   stream (retry/repair episodes are counted in `coding_retry_events` or
   the saga's equivalent). Exhaustion is a normal, expected transition.
3. **Escalation is the last transition, not the first.** Escalate only when
   the plan's options are genuinely exhausted, and escalate with the cause,
   the attempts made, and the decision the owner actually has to make.
4. **Terminal states settle.** When a saga reaches a terminal state, its
   projections settle and its open retry/repair events close in the same
   transition. A terminal task that still looks in progress is a defect.
5. **Cancelled is terminal.** A cancelled task is never resumed in place;
   revival supersedes it into a fresh lineage linked to the original.

## Replicate the failure before you trust the branch

Script the IoClient double at the failing boundary. A `forge-ci` double can
return a failed Stage-2 report, a `branch-guardian` double can return an RC
reset CAS mismatch, and a `release-orchestrator` double can report failed
post-deploy smoke and then acknowledge rollback. A supervisor double can
report a live PID and then a valid stop proof. A store double can reject a
stale revision.
The end-to-end in-memory scenario asserts the ordered event stream takes the
reconciliation branch and returns — or escalates with cause when the budget
is spent. Verify actual embedded service behavior at Stage 2 with disposable
PostgreSQL 16 and embedded NATS. See
[Replicate Incidents as Sagas](../replicate-incidents-as-sagas/SKILL.md).

## Verify

For any saga you touch: the happy path and every failure branch have
end-to-end in-memory scenarios; each scenario asserts the emitted events and
the final state, not just the absence of an error; escalation scenarios show
the budget being consumed first. Report which branches exist, which are
tested, and which failure modes still have no planned continuation.
