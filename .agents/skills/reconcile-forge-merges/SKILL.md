---
name: reconcile-forge-merges
description: Use when a Forge branch, pull, or publication meets divergence from main — merge conflicts, a manual change in the same files, or generated files that differ. Express the conflict set as data first, resolve only the mechanical classes automatically, and escalate semantic conflicts as decisions.
---

# Reconcile Forge merges

Conflicts detonate at merge time only when divergence is allowed to
accumulate invisibly. Following the Forge way (see
[The Forge Way](../forge-way/SKILL.md)), express the merge context as
inspectable data **before** touching the working tree, then let the saga's
reconciliation branch consume it (see
[Reconcile Forge Sagas](../reconcile-forge-sagas/SKILL.md)).

## Scan first: the conflict set as data

Trial-rebase or trial-merge the branch onto current main in a scratch
worktree and classify every conflicted path:

- **Task-owned** — files this task's own change touches, where main's side
  did not change the same region.
- **Generated** — files produced by a build or generator command, which
  carry the command that regenerates them.
- **Manual change** — a human edit in the same region, made outside the
  task. Preserve it; it is never silently overwritten.
- **Shared semantic** — both sides changed the same logic in ways whose
  correct combination is a judgment call.

The scan's output is machine-readable: clean, mechanically resolvable, or
needs judgment — decided before any file is modified.

## Resolve only the mechanical classes

1. **Generated files are regenerated, never hand-merged.** Run their
   generator on the reconciled inputs and take the output.
2. **Task-owned conflicts replay the task's change** onto the new base,
   then re-run the affected tests.
3. **Manual changes are preserved and built around.** Rebase the task's
   work so the human's edit stands; if the task's change and the manual
   change genuinely collide in one region, that region is shared semantic.
4. **Shared semantic conflicts are never auto-resolved.** They leave the
   tool path and reach the owner as a decision: the two versions, what each
   does, and what combination is proposed — not as a stalled merge.

## After any resolution

Re-run the affected gates on the reconciled tree (the branch pipeline:
fmt, imports/pub-use, compile, unit and component tests, in-memory
integration). A resolution that has not re-proven the tree is a guess.
Record what was resolved, by which class, in the publication's event
history.

## Never

- Never hand-edit a generated file to settle a conflict.
- Never resolve by discarding the other side wholesale (`--ours` /
  `--theirs` across a file) outside the task-owned class with the diff
  inspected.
- Never let a conflict surface for the first time at publication; scan
  early, while the branch is still cheap to move.

## Verify

Report the classified conflict set, the resolution applied per class, the
manual changes preserved, and the gate results on the reconciled tree.
