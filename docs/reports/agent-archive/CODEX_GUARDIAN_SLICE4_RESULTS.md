# Branch Guardian Slice 4

Base `58cc49bf7` on `feature/codex`, matching the local `origin/main` at job start. Slice 3 was absent from that snapshot. The guardian input uses the proposal's `repository`, `ref_name`, `before_oid`, and `after_oid` fields.

## Changes

| Area | Result |
| --- | --- |
| PostgreSQL | Added migration **0086**, the next number after 0085. It adds `branch_anchors` and `branch_defects`, extends the kernel lifecycle kinds, and enforces the internal owner boundary for reads and writes. Existing migrations were preserved. |
| JetStream | Declared `FORGE_GUARDIANS` and `FORGE_DEFECTS` in the Mission Control topology and wired stream provisioning through Forge K8s. Both use bounded, file-backed retention. |
| Guardian | Added typed main and rc configuration, an injectable main turn, in-process `guardian.turn.claim@1` and `guardian.turn.settle@1` bridge bindings, and local Git rollback-object construction. |
| Deployment | Production bootstrap, the GitHub compare-and-swap writer, durable PostgreSQL settlement and outbox delivery, the Order-2 executor, and the runtime role and deployment declarations remain pending. |

## Verification

- PostgreSQL 16.14 accepted the complete chain in a fresh database and migration 0086 in a second database already at exactly 0085. Both recorded 0086. Both tables exposed matching read and write RLS predicates. Under `forge_coding_reconciler`, both databases allowed an internal matching-owner anchor insert, rejected a cross-owner insert and hid the anchor from cross-owner and external reads.
- Forge K8s standard suite passed 148 tests with zero failures and 21 explicitly ignored tests. The Forge Clients guardian stream contract passed against the scripted JetStream driver.
- The checkout contains pre-existing unrelated untracked files. The slice commits preserve those files and use the existing checkout.
- Rust 1.97.1 Forge PostgreSQL library suite passed 193 tests with zero failures. Forge Repo reported zero core-layer and process-exec errors.
- `forge-work --features publication --lib branch_guardian` passed all four named tests. The pass turn delivered an encoded workspace wake to the settlement double. The failure turn began with the rejected tree at the simulated remote head, restored the healthy tree and delivered a defect packet to the settlement double. A separate test used Git to construct the rollback object and asserted its tree and sole parent. The destination test rejected a wrong contract version, mismatched payload and unauthorized principal before ledger effects.
- Forge Scene `bdd_branch_guardian` passed both lifecycle scenarios. `bdd_forge_jetstream_provision` passed both tests.
- The candidate-tested single-pod Order-2 gate, protected live broker proof, HTTPS host admission, and K3s rollout were unrun. The production runner, store/outbox and ref-writer composition is missing, and there is no reviewed guardian binary to pin. No live ref or cluster change was made.

The slice commits are on `feature/codex`. The tracked tree is clean after recording this report. Unrelated files were already untracked at job start and remain in the checkout.

Verdict: Incomplete. The migration, stream provisioning and offline guardian turns passed their executed checks. The production main guardian remains undeployed.
