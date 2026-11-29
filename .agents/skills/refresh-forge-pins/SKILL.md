---
name: refresh-forge-pins
description: Use when submitting, resubmitting, or publishing Forge work whose base revision or policy digest may be stale, and when a dispatch or publication is rejected with result_mismatch. Pins are checked and refreshed deterministically before submission — never discovered stale by a 409 after it.
---

# Refresh Forge pins

A Forge submission pins two things: the `base_revision` it was planned
against and the policy digest of the live snapshot. Main moves while work is
in flight, so a pin going stale is a normal event with a planned
continuation (see [Reconcile Forge Sagas](../reconcile-forge-sagas/SKILL.md))
— not a surprise and never a reason to resubmit blindly.

## Check before you submit

Before any dispatch or resubmission, compare the task's pinned
`base_revision` and policy digest against the live main tip and the current
snapshot. This check is deterministic and local: it needs no submission to
discover the answer. If either pin is stale, refresh first — a submission
knowingly sent on a stale pin wastes a workflow generation.

## Refresh by the rules

1. **Content-preserving only.** A refresh rebases the work onto the new tip
   and must produce an identical tree diff: the change the task makes is the
   same before and after. Verify by comparing the diff, not by trusting the
   rebase exit code.
2. **One refresh per generation.** If the refreshed work goes stale again,
   that is a new generation's decision, not a loop. Record each refresh.
3. **Re-run the branch gates after refreshing.** fmt, the imports/pub-use
   check, compile, unit and component tests, in-memory integration — the
   refreshed base is a new claim and earns its own green.
4. **Record it as an audited event.** The refresh, the old pin, the new pin,
   and the digest it now carries belong in the event stream, with the actor.
5. **Update both pins together.** The resubmission carries the refreshed
   base revision and the current policy digest as a pair; dispatch rejects
   a mismatch of either as `result_mismatch`.

## Never

- Never submit on a pin you have not just checked.
- Never force a refresh through a conflict by hand-editing the merged
  result; a conflicting refresh leaves the pin path and enters merge
  reconciliation (see [Reconcile Forge Merges](../reconcile-forge-merges/SKILL.md)).
- Never treat a `result_mismatch` rejection as a system failure. It is the
  pin check working — refresh and resubmit.

## Verify

Report the pin you checked against (tip SHA and digest), whether a refresh
was needed, the diff-identity evidence if one happened, and the gate results
on the refreshed base.
