# RC smoke 403 denied — results

## Status

Fixed on `5f86543c9` (current main). The failing release was `58cc49bf`
(`forge-rc-smoke-01`). No migration files were edited.

The offline NATS suite does not reproduce the 403. With `FORGE_RC_SMOKE`
unset, `RcSmokeTarget::from_env_fail_closed` is `None` and each flow returns
before `submit_task`. The rejection was reproduced with the chart's SQL
provisioning (`provision.sql` + `apply.sql` + `management/grant-runner.sql` +
`management/verify.sql`) on embedded PostgreSQL 16, which is the database the
in-process front door uses when the suite is pointed at that cluster.

## Root cause

Admission regression. A legitimate kernel `Start` that supplies artifact bytes
is denied by `artifacts_boundary_select` before any grant or token check runs.

Every coding submit builds an `ArtifactBlob` (`build_coding_start`).
`PgKernelStore::insert_artifact_tx` stores it with:

```sql
INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body)
VALUES ($1, $2, $3, $4) ON CONFLICT (sha256) DO NOTHING
```

PostgreSQL applies the SELECT policy to the new row of `INSERT ... ON CONFLICT
DO NOTHING` even when no existing row is present. Migration 0085 defines
`artifacts_boundary_select` so that `USING` is true only when a `sub_events`
row already links that `sha256` to an orchestration for the current owner and
boundary. That link cannot exist until the insert commits. The statement is
therefore `SQLSTATE 42501` (`new row violates row-level security policy for
table "artifacts"`).

`map_adapter_err` maps `42501` to `KernelError::Unauthorized`
(`kernel_store_rows.rs`). `to_work_err` maps `Unauthorized` to
`WorkError::rejected(403, "denied")` (`kernel_dual_write.rs`). The smoke
prints that as `dispatch submit: Rejected { status: 403, code: "denied" }`,
which matches the pod log (no `mode_not_granted` / `profile_not_granted`
suffix).

Migration 0086 already records a same-transaction proof in
`forge_kernel.artifact_tx_proofs` from a `BEFORE INSERT` trigger, and it
explicitly leaves the 0085 SELECT policy unchanged. The proof is never
consulted by the conflict check, so the insert still fails.

SQL evidence on the HEAD policy, as `forge_agent` with `forge.kernel_owner`
and boundary `internal` set: a plain `INSERT` succeeds; the same statement
with `ON CONFLICT (sha256) DO NOTHING` fails `42501`. The kernel regression
test against HEAD `grant-runner.sql` fails with
`Unauthorized("new row violates row-level security policy for table \"artifacts\"")`.

This is not a missing smoke credential, grant row, token scope, or relay
owner. The submit shape the harness already presented is the one the kernel
requires.

## Fix

`grant-runner.sql` (applied after migrations by the chart, `setup-postgres.sh`,
and `DisposablePostgresCluster`) now, under the version=86 gate, installs
`SECURITY DEFINER` function `forge_kernel._artifact_same_tx_proof(text)`. It
returns true only when the current transaction id, `forge.kernel_owner`,
`forge.kernel_boundary`, and sha256 match a row in `artifact_tx_proofs`.
`artifacts_boundary_select` keeps the 0085 `EXISTS (sub_events JOIN
orchestrations)` clause and ORs that function. Post-commit visibility is
unchanged: after commit the same owner sees no row without a sub-event, and
another owner sees none. A second insert of the same bytes still dedups.
`verify-fsm-event-kernel.sql` requires the policy qual to call
`_artifact_same_tx_proof` and requires `EXECUTE` for `forge_agent` only.

Regression test `pg_kernel_start_admits_on_conflict_artifact_insert_for_scoped_owner`
(`tests/kernel_store_postgres.rs`) fails on the HEAD policy and passes after
the grant-runner change. It also checks content-addressed reinsert and that
another owner's `LoadArtifact` is `ArtifactLoaded(None)`.

## Harness notes

These are not the 403. They are what the live suite still had to match once
submit was admitted. The smoke still uses the real admission path.

- Flow 03. nats-server 2.15 publishes
  `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES` from `getNextMsg` on the pull
  past `max_deliver`, not from the delayed NAK that reaches the limit. The
  flow now does that extra pull and expects no worker delivery.
  `record_max_delivery` links `task_delivery_alerts.event_id` only when the
  advisory sequence matches a `jetstream_outbox` receipt for that owner,
  event, and profile. A direct publish never writes that receipt, so the
  flow pumps the dual outbox (the same shape the SQL suite already uses)
  instead of injecting an unlinked message.
- Flow 04. `forge_agent.workspace_sync` has a global `UNIQUE (namespace,
  claim)`, and every flow enrolls the fixed claim
  `forge-{agent}-proxy-smoke-workspace` under its own owner. The chart runs
  the SQL suite and the NATS suite on one database, so the second enroll was
  `23505`. Before enroll, the harness deletes other owners' rows for that
  exact namespace and claim. The unique constraint is unchanged.
- Catalog count for `forge_agent` base tables is 67. Review approval loads
  open finding ids; progress kind, usage metrics, and the cancel outcome
  follow the current worker contract; the workflow thread stays up for the
  life of the driver.

## Acceptance

- SQL suite `rc_external_sql_and_saga` on the provisioned cluster: ok (8.24s).
- Then all five `rc_external_nats_and_db_flows` tests on the same database
  and a fresh JetStream 2.15.3 broker with the chart's users: 5 passed, 0
  failed (21.15s).
- `cargo test -p forge-k8s`: every executed test passed. Ignored tests are
  the existing helm-binary and live-cluster opt-ins.
- `forge-repo check-core-layers`: `Core layer check: 0 error(s)`.
- `git diff` names no file under `sql/migrations/`.

Verdict: PASS
