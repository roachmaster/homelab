# Schema apply post-commit timeout — results

## Defect confirmation

Before the reporting and budget change, a component test drove `SchemaTask` apply with three successful phase exits and then `ProcessError::TimedOut { elapsed: 60.019s, cleanup_confirmed: true }`.

That reproduced the live failure:

- The error was `K8sError::Process`, displayed as `k8s process execution error: process timed out after 60.019s (cleanup_confirmed=true)`.
- The text did not name a committed catalogue version.
- The timed-out request was the fourth phase. Its stdin contained `BEGIN READ ONLY;` (`verify-schema`). The third request's stdin contained the migrate `COMMIT;`.
- The migrate request and the verify request both used `TimeoutPolicy::Bounded(60s)`.

The confirmation test was then replaced by the contract tests in `src/rust/infrastructure/forge-k8s/tests/schema_apply_report.rs`.

## Duration used to size the verify budget

PostgreSQL 16 is not installed in this environment (`/usr/lib/postgresql/16/bin` is absent), so the local 1–2s-per-script figure was not re-timed here. The pod-side number from the 2026-12-10 apply is a lower bound: verify was still running when the subprocess was killed at **60.019s**.

Static size of the current catalogue, walking `\ir` the same way the renderer inlines files. Re-walked again in this session; the counts matched:

| Phase | Root script | Inlined files | Bytes |
| --- | --- | ---: | ---: |
| verify-schema | `management/verify.sql` | 56 | 733841 |
| verify-runner | `management/verify-runner-privileges.sql` | 1 | 7355 |
| verify-behavior | `tests/schema.sql` | 1 | 1758 |

56 files at the local upper bound of 2s is 112s for verify-schema, already past the 60s kill. The pod path also pays for `kubectl exec`. The per-file allowance is therefore 4s (2s local upper bound, doubled).

Applied budgets:

- verify-schema: `max(180, 56 * 4) = 224s`
- verify-runner and verify-behavior: `max(180, 1 * 4) = 180s` (the floor, three times the 60.019s kill)
- provision, preflight, and migrate: `command_timeout_secs` (60s)

`k3s.schema_verify_timeout_secs` is the floor (default 180, valid 1..=600). A verify phase whose inlined files exceed that floor uses the 4s-per-file allowance instead. The result is capped at 600s. The same number is passed as kubectl `--request-timeout`, so the API request does not expire ahead of the process budget.

## Idempotent resume

Re-apply at head was already a no-op inside the migrate transaction. `apply.sql` guards each migration with `NOT EXISTS` on `forge_agent.schema_migrations`, and preflight rolls that transaction back. A database already at the catalogue head still runs the migrate subprocess; the transaction commits no new versions, `grant-runner.sql` re-asserts grants, and the verify phases run. The contract test locks the head-version guard in the migrate stdin and a second apply that returns `outcome: applied` with `committed_version` set.

The migrate phase was not changed to skip when the head version is present. `grant-runner.sql` runs after `COMMIT` in the same subprocess, so skipping the whole phase would skip grants.

## Report contract

- A process failure in provision, preflight, or migrate says the phase failed before migrate commit and that nothing was committed. CLI exit 1.
- A process failure in a verify phase after migrate has returned success is `schema apply committed version <head>; verify phase <name> did not finish: ...; the migration is durable; re-run apply to finish verification`. CLI exit 2.
- A non-zero verify exit (drift) is still `CommandFailed` and exit 1. The command text includes `after migrate committed version <head>`.
- A finished apply reports `outcome: applied` and `committed_version`.
- A check or render report omits `committed_version`. That JSON still deserializes (`#[serde(default)]`), and the contract test round-trips it.

## Gates

Reconfirmed 2026-12-11 on this tree. The inlined-file walk matched the table above (verify-schema 56 files, 733841 bytes; catalogue head version 85, 84 applied migrations, `0055` held). PostgreSQL 16 is still absent (`/usr/lib/postgresql/16/bin` and `/usr/bin/psql` are missing), so the local 1–2s figure was not re-timed. The 60.019s pod-side kill remains the measured lower bound used to set the 180s floor.

- `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s`: exit 0. 152 passed, 0 failed, 21 ignored (live cluster, Helm, and JetStream cases left ignored). `tests/schema_apply_report.rs` passed 4 tests.
- `check-core-layers`: `Core layer check: 0 error(s)`.
- `check-process-exec`: `Process-exec guard: 0 error(s) (2401 files scanned, 7 allowlisted sites across 6 files)`.
- `forge-scene` `bdd_schema_rollout_safety` matches `PostgresSchema` with `..`, so the new budget field does not change that fixture.
