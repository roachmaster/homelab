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

1. **Feature → main.** Unit tests explore pure behaviors such as parsers,
   validators, transitions and digest math. Component tests exercise the
   production registrar, freeze behavior, Bridge and port contracts over
   in-memory doubles. In-memory saga scenarios pin event order, correlation,
   revision progression and convergence without repeating lower-level cases.
   Branch tests run with zero DB and zero NATS. The [Two-Evidence Merge
   Law](../../../AGENTS.md#stage-1-feature-approval) limits feature approval to
   a passing unit test run and a passing in-memory component test report for
   the exact candidate tree. Required static guards run inside those suites.
2. **Main → main verified.** Cross-crate `forge-scene` integration sagas
   exercise production composition with embedded NATS and disposable
   PostgreSQL 16 seeded through production registrars. The report for the
   main commit and tree establishes `main_embedded_passed`.
3. **Main verified → RC.** `forge-rc-smoke` exercises the release candidate
   against external PostgreSQL 16, NATS JetStream, K3s network and admission
   policies, and installed systemd/Helm credentials and mounts. The green
   smoke report establishes `rc_passed`.
4. **RC → live QA.** The protected release path activates `/owned/latest` and
   records `deployed` on the rollout receipt. Live canary/smoke and the ordered
   `make ui-qa` browser groups establish `qa_passed`.

Each stage owns its evidence and failure continuation. See the
[four-stage SDLC](../../../AGENTS.md#2-four-stage-sdlc).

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
