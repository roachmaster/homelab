---
name: forge-way
description: The Leo way — the heart of the Forge mantra. Use before any Forge design, implementation, review, or publication work. Express the context before allocating runtime I/O, enforce invariants through the factory, hide data behind boundaries, and build knowledge in test layers so the system is known before it is trusted.
---

# The Forge way

This is the operating philosophy for all Forge work, stated by Leonardo. The
mantra it serves: **when everything is known and tested, then we have
security.** Every other Forge skill assumes this one.

## Express the context before allocating the world

Every crate states what it provides and what it requires as data — binding
constants owned by the port-owning crate, factories, and an effect-free
`register()` in its `boot` module. The factory validates the whole graph at
freeze: duplicates, missing requirements, and ordering errors are rejected
before a single runtime I/O resource is allocated. No database connection, no
process, no file handle exists just to prove the system is coherent. Logic is
worked through as pure structure first; runtime I/O is allocated once, at the
end, by the composition root.

## Encapsulation is the enforcement mechanism

This is data hiding at its finest. Internals — adapters, SQL, process
handling — stay behind the boundary. Consumers see only the contract: the
bindings and the `IoClient` ports. The invariants are provable precisely
because there is no path around the boundary for an effect to leak through.
The test of real encapsulation is substitutability: an in-memory double under
`boot::memory` declares the same provides binding and stands behind the same
boundary, and the rest of the system cannot tell the difference.

## Invariants, not platforms

The system is built on invariants enforced by the factory, so it does not
matter whether gates run on Mac or Linux — the conformance checks prove the
same invariants on any host. Platform is never a decision point or a deferral
reason. A gate that fails on one platform only is a defect: file it and keep
going. A gate result produced by a stale build cache is not a result; verify
from a clean target before claiming green.

## Knowledge in layers

1. **Unit tests** explore basic behaviors — the building blocks of the
   mathematical universe: parsers, validators, state transitions, digest
   math. Pure logic, no I/O.
2. **Component tests** establish the boundaries: one crate's boot registrar,
   freeze behavior, and port contracts, exercised over its own doubles.
3. **End-to-end tests, in memory**, compose the proven blocks and boundaries
   through the expressed context and replay the sagas, asserting ordered
   event streams, correlation continuity, revision progression, and terminal
   convergence. They never re-test what the lower layers already pin.

## Failure is an event, not a stop

A failure inside a saga triggers the next set of events in the saga; it does
not halt the process. Every failure mode that matters gets a planned
continuation, expressed up front like the boot context — see
[Reconcile Forge Sagas](../reconcile-forge-sagas/SKILL.md). Escalation to the
owner is the terminal transition of a reconciliation branch, reached only
when the plan's options are genuinely exhausted, never the default response
to the first failure.

## Determinism orchestrates, agents judge

Pins, conflicts, merges, and gate sequencing belong in deterministic scripts
and Rust commands with machine-readable results. Skills tell agents when to
invoke them and how to judge what comes back. An agent never improvises a
merge, a pin refresh, or a reconciliation by hand when a tool exists to
express it.

## The point

The system runs itself. Work flows from submission to deployed through known,
tested, invariant-checked paths. Submitted, merged, and deployed are distinct
states and are never conflated. The owner is pulled in only where judgment is
genuinely theirs, and then as a decision — never as a stall.
