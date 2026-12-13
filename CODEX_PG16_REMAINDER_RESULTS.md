# PostgreSQL 16 census remainder

## Delivery retry scope

The baseline reproduced five failures across three causes.

- `pending_main` failed with SQLSTATE `42501`. The fixture wrote a terminal status through a fresh `postgres` session without `forge.coding_owner`. The write reached `delivery_sync_post_merge → delivery_register_post_merge → delivery_enqueue_successors → delivery_retry_observe`. For a terminal verification, the last function requires the session owner to match the ledger owner. The downstream retry guard runs as `forge_agent_owner` and checks the session principal and the delivery lineage's owner and project. The fixture's superuser session qualifies as a principal. The production verifier uses `forge_coding_reconciler` and supplies the owner in its scoped transaction. The fixture now sets the owner locally in the same SQL batch as the terminal write.
- `mixed_workers` got no repair lease. Its synthetic post-merge row named a random native action, so registration could not read the action's frozen `expected_main` or advance the registered head from the qualified baseline. Successor enqueueing ignored the failed verification for the other commit. The fixture now seeds a completed native action with the frozen expected Main and uses the verifier's owner for the terminal write.
- `completed_orphan`, `deadline_observer`, and `expired_write` fail with SQLSTATE `42702` through the real `forge_coding_reconciler` worker path. `PgExternalDeliveryStore::checkpoint` routes expired observations to `forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb)`. In M0070 the function declares a PL/pgSQL row variable named `w` and aliases the workflows table as `w` in the delivery grant query. PostgreSQL rejects `w.owner_id` in that query before receipt settlement or the post-merge trigger. Replacing the installed function requires an additive migration that disambiguates those names while preserving grant and settlement behavior. The migration awaits dispatch allocation.

## Grant-runner concurrency

The 0093 gate reported `tuple concurrently updated` at the schema ACL update in `grant-runner.sql:345`. The `apply.sql` transaction releases its advisory lock before the grant script begins, so concurrent rollout sessions can update the same catalog tuple. The test uses the apply/grant sequence also used by Mission Control setup and the K3s migrate phase. The grant runner now holds the existing migration key `(20261111, 1)` as a session lock across all grant batches and included scripts. It explicitly releases the lock on success. PostgreSQL releases it on disconnect if noninteractive psql exits early. One focused run against the original script passed, so this job did not reproduce the reported intermittent collision.

## Final verification

Base commit `fa6766682dfd02299e867f761447de127b84c4a0`. Tested source tree before adding this record `d4a27b5cfb841ba8fbf581cac99082c5ea35b4a0`. Rust 1.97.1 and disposable socket-only PostgreSQL 16.14.

```sh
cargo test --offline --locked --manifest-path src/rust/runtime/Cargo.toml \
  -p forge-postgres --features test-support \
  --test main_merge_admission --test schema_rollout --no-run
```

Both binaries ran with `--test-threads=2`, `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`, and `FORGE_SQL_DIR` pointing at the candidate SQL. Builds ran outside PRoot. The runtime wrapper supplied the fixture's fixed PostgreSQL path and a passwd entry for UID 1000. Initial setup attempts encountered the absent PostgreSQL path, the absent passwd entry, and a linker fault while building under PRoot.

| Suite | Result |
| --- | --- |
| `schema_rollout` | Exit 0. 8 passed, 0 failed, 0 ignored. The concurrent runners shared one committed migration history. |
| `main_merge_admission` | Exit 101. 4 passed, 3 failed, 0 ignored. The two corrected fixtures passed. All three remaining failures reported the M0070 ambiguity. |
| `git diff --cached --check` | Passed. |

All assertions and tests remain in place. The wider package census and promotion gates were outside this run. The job's Cargo target directory was removed before writing this record. The checkout had no Cargo target directory.

**Verdict** — Grant-runner concurrency and two fixtures are repaired. Three observer tests remain blocked pending an allocated additive migration for the M0070 production defect.
