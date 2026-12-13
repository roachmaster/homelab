# Q13b results

The isolated `feature/codex` branch was rebased onto `origin/main` at `4494768066d75fdb4b6708ba893e339f461cfbba`. That revision contains Q13 at `1fdabb6ae` and Q15's work queue. Verification ran on source commit `6da26a70d70250b1b5ed5c041205dde30a41e07c`, tree `b7b83e167318364548d8b7207e0a807fc4adb1a7`. The final commit also contains this record and is local for harvest.

## Verified behavior

- The GitHub publication client validates the workspace candidate and both evidence references, creates a PR with `POST /pulls`, and adopts the exact candidate after a lost create response or on replay after merge. The fixture exercises one POST and compares the replayed PR-ready payload byte for byte. The event ID is derived from the work item, workspace lease, head, and tree. Broker publication was unverified.
- The Stage 1 delivery handler uses the candidate, evidence, and ledger ports. The fixtures cover successful merge, stale head, digest mismatch, merge-time head conflict, failed denial persistence, and replay. The mock GitHub HTTP test checks the merge-time head and tree, verifies the exact SHA passed to GitHub's merge API, and recovers the actual main revision on replay. Settlement is fixture-driven.
- The socket-only PostgreSQL 16 test exercises the production denial and merge transactions as `forge_coding_reconciler`. A replay records one denial or merged fact, and a successful merge records the actual main revision and both artifact references, enters `stage2_main`, and advances the work item version once.

## Outstanding production bindings and kernel defect inputs

- **Writer completion.** The coverage implementation Job has a read-only checkout root and Git metadata, a scoped writable source subpath, and no trusted completion projection joining its Job UID with a workspace lease and Q15 work item. The supervisor's UID binding applies to admitted workspace orders. The installed workspace-control binary still handles wakeups and the legacy receipt path, and its entry point falls outside the guardian-only host fence. Local commit, Job-bound handoff, and HTTPS push with the per-agent token remain open. The token files remain a cutover check.
- **Completion durability.** Q15 clears the active lease on stage advance. Preserve a durable binding between the claim, Job UID, workspace lease, and exact candidate before that transition. The kernel outbox binds each publication to a sub-event, while Q13's PR-ready route uses the per-agent workspace broker principal. A production completion event and publication binding are still required to prove one broker event across replay and restarts.
- **Evidence authority.** The kernel can store content-addressed bytes. Reads require an entitled sub-event reference, and the artifact row carries no authenticated verifier identity. The frozen policy digest exists, but the installed candidate path lacks the prescribed Stage 1 suite, execution profile, and verifier binding. The producer and authenticated resolver are still open. A shared database role or a verifier field supplied by the Job would not establish this authority.
- **Guardian delivery.** The production binary does not pull `main-pr-ready` with this handler. The installed adapter needs trusted evidence and candidate admission plus a durable Order-2 handoff of the actual merged main commit and tree. The existing generic main notification reaches Order 3. The Order-2 fail-closed guard, event relay, migrations, charts, and Q22 release orchestrator were untouched.

## Final verification

Rust 1.97.1. Commands below ran from the isolated checkout. The combined runtime run used `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1` and the provisioned `/workspace/q13b-tools/run-with-pg16` Cargo runner for PostgreSQL 16.14.

| Command | Result |
| --- | --- |
| `cargo test --offline --manifest-path src/rust/runtime/Cargo.toml -p forge-work --features worker,publication --no-fail-fast -- --test-threads=4` | 762 passed. |
| `cargo test --offline --manifest-path src/rust/runtime/Cargo.toml -p forge-work --features worker,publication -p forge-postgres --features forge-postgres/test-support --no-fail-fast -- --test-threads=4` | Forge Work 762 passed. Forge Postgres 279 passed and 11 failed. The Stage 1 denial and merge-fact fixture passed in this run and in an isolated gated invocation. |
| `cargo test --offline --manifest-path src/rust/kernel/Cargo.toml -p forge-clients --all-features --no-fail-fast` | 131 passed and one protected-root test ignored. |
| `cargo test --offline --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s -p forge-host --no-fail-fast -- --test-threads=1` | 365 passed and 22 opt-in tests ignored. Includes the guardian mock GitHub test. |
| `owned_pvc_stager_chart --include-ignored helm_renders_seven_owned_pvcs_database_ro_projection_and_stager_sidecars` | The compiled Helm test reproduced the supplied `forge-release-manual-projection` versus `forge-workspace-local` assertion. |

The PostgreSQL failures included the supplied expected-subject assertion in `branch_guardian_postgres`. The prior Q13b base checks reproduced the failures in `delivery_workers_scalar` (1), `kernel_slice2_dual_write` (2), `main_merge_admission` (5), and `native_ci_v4` (1) on the earlier unmodified main revision. The remaining failure, a `psql timed out` in `default_grok_assignment_keeps_frozen_roles_with_agy_option_configured`, passed alone under the same disposable gate. Live NATS, the external RC environment, and host token cutover were unverified. Logs are in `/workspace/q13b-tools` with the prefix `q13b-cont-`.

The edited Rust files passed `rustfmt --check`, and `git diff --check origin/main` passed. The history was consolidated to one substantive commit before writing this record. `cargo clean` removed 6.4 GiB, and the isolated target directory, checkout `target/`, and `src/rust/target/` were verified absent. The shared crate registry cache was preserved.

Verdict: PARTIAL / BLOCKED. PR reconciliation, stable PR-ready identity, mock GitHub merge and settlement, and disposable PostgreSQL persistence are verified. Production writer completion, authenticated evidence, live guardian settlement, and Order-2 continuation remain open.
