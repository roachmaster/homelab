---
name: improve-forge-coverage
description: Use Forge's Rust AST and line coverage to find missed production behavior, exercise it through the real provider with existing typed I/O doubles, and verify the gain. Use for Homelab coverage audits and test batches.
---

# Improve Forge coverage

Start with [Wire Forge Providers](../wire-forge-providers/SKILL.md). For new executable feature scenarios, use [Write Forge BDD Tests](../write-forge-bdd-tests/SKILL.md).

## Find the behavior

1. Record the source revision and working-tree state. Reuse a baseline only for the same source and coverage configuration. Use the repository's pinned toolchain, assigned target cache, standard target and feature selection, and declared database scope.
2. Export the Forge Rust AST and LLVM line data from that run. Join by repository-relative path and source span. Rank crates and modules by uncovered executable lines, then identify the enclosing function or method and its uncovered ranges. Keep unmeasured AST spans visible. Keep file-level evidence for lines outside mapped items.
3. Read the production entry point and the tests for the selected span. Choose a complete behavior that reaches the branch. Check which injected port the existing tests use and which production decisions their call path reaches.

From a clean repository root, set `coverage_evidence` to a new directory outside the checkout. Use cargo-llvm-cov 0.9.2 and the pinned toolchain with its matching LLVM tools.

```sh
cargo run --manifest-path src/rust/ci/Cargo.toml --offline --locked -p forge-ci --bin forge-ci-coverage -- "$coverage_evidence" "$(git rev-parse HEAD)"
forge-repo rust-ast src/rust --format json > "$coverage_evidence/ast.json"
```

The collector writes `summary.json`, a union of tracked executable source lines in `lines.lcov`, the source and report digests in `evidence.json`, and each peer’s LLVM exports. The protected verifier issues the action-bound receipt used by delivery. Run the repository's Forge binary from the assigned build cache or its normal Cargo entry point.

## Infinitesimal IO Client Factory Provider Design Pattern

Composition selects the typed `IoClient` and supplies it to the factory. The factory binds it to a typed `InstanceProvider`. That provider is the service locator for the bound client and defines its acquisition scope. The consumer acquires the client, makes the decisions, and sends prepared requests through it. In tests, select the scripted client through the same construction path.

Keep module declarations, imports, and re-exports in `boot/mod.rs`. Define the configuration, registrar, and factory in sibling files under `boot/`. Register and freeze before creating the consumer.

- Call the real consumer, provider, or command path. Replace its injected `IoClient` or existing consumer-owned port with the repository's memory, spy, or scripted implementation. A higher-level double that replaces the target provider bypasses that provider's production decisions.
- Let the fixture implement I/O and storage. Script exact requests and responses or maintain the storage state the provider reads and writes. Reject unexpected requests. Keep authorization, selection, retry, and workflow transition decisions in production code.
- Assert the observable result and effects. For rejection, check the exact outcome and the absence of writes or submissions. For replay, check durable evidence and duplicate effects. For failures after acquisition, check rollback, cleanup, and lease ownership.
- Reuse typed memory stores, controlled clocks, and owned fixtures. Use a small local fixture when process or filesystem behavior itself is under test. Where the target constructs I/O internally, introduce only the smallest typed injection point that preserves normal factory wiring and production checks.

The [Native Jenkins lifecycle fixture](../../../src/rust/runtime/forge-work/publication/src/native_jenkins/lifecycle_tests.rs) shows this pattern with a real provider, a scripted store and transport, and a controlled clock. It verifies one saved action across pending observations, cancellation, and durable evidence.

For protected proofs, select the byte reader at composition and inject it through the factory. The proof provider hashes, decodes, and validates the evidence. Use the production client for ownership and filesystem checks and a scripted `IoClient` for the provider's decision tests. The [native pass proof tests](../../../src/rust/runtime/forge-work/publication/tests/native_pass_proof.rs) construct the real provider with this pattern.

## Verify and record

Run focused tests first. Run matched consolidated coverage after a coherent batch. Report covered, uncovered, and total measured lines and the newly exercised production spans. Account for measured test code and changes to the denominator. Keep required CI gates and coverage exclusions intact.

For SQL transaction semantics, use the sanctioned disposable PostgreSQL pipeline with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`. Exercise Rust decisions and storage contracts through typed doubles in the branch suite. Report which SQL assertions ran and which database behaviors still need the disposable fixture.
