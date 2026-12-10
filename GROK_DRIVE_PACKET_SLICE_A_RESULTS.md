# Drive packet automation Slice A on feature/grok

## Branch tips

- feature/grok before reset: `cb687f28998bc9b93ea098f5a77165d7c6dbd9be` (local RC smoke commits; the same work is on main as PR #146)
- Base after reset (`origin/main`, PRs #143–#146): `93abebfd4be9c6ad0bf6a37fa3ef4c162d165ca1`
- Packet commit: `2f522f6d35d23a29480ad6e79a6339f39ba708cf` `Land Drive packet automation Slice A on current main.`
- Reconciliation commit: `3a5595f6f8113fb6465b34786377001d977edad0` `Route Drive packet relay through the landed Slice 2 outbox.`
- Implementation tip: `3a5595f6f8113fb6465b34786377001d977edad0` (parent `2f522f6d3`, grandparent `93abebfd4`). This results file is the commit after that tip.

No Slice A results file existed, so there was no Verdict line to delete. The working tree started clean, detached at `origin/main`.

## Digest

- Path: `/workspace/home/forge-drive-packet-automation-slice-a-on-ee58a139.patch`
- Bytes: 183067
- SHA-256: `e0f80ffdde1f14c09a651f989e6a3f02207de00cd9af2d3ea763dea40ad0d14b` (matches)
- Authored on `ee58a1399`. `git apply --check` failed on four files. Those four were excluded from the apply. Everything else applied.

`schema_admission.rs` is untouched. `pub(crate) const REQUIRED_MIGRATION: i32 = 83;`
No SQL migration, `Cargo.toml`, or `Cargo.lock` is in `93abebfd4..HEAD`.

## 0085 artifact RLS

0085 does not block the DrivePacketService transaction. The policy was not changed.

`artifacts_scoped_insert` is an INSERT `WITH CHECK` that requires a non-blank `forge.kernel_owner` and `forge.kernel_boundary` in `('internal', 'external')`. `DrivePacketService` calls `KernelStoreRequest::Start` on `PgKernelStore` constructed with `VisibilityBoundary::External`. `PgKernelStore::run_tx` calls `bind_rls_scope_tx` before `insert_artifact_tx`. That insert is `INSERT ... ON CONFLICT (sha256) DO NOTHING` and does not read the row back.

`artifacts_boundary_select` only applies to SELECT. It allows a row when a `sub_events` row with the same `sha256` belongs to an orchestration whose `owner_id` matches `forge.kernel_owner` and whose `visibility_boundary` is visible to the caller. External can see external. The sub-event is inserted later in the same transaction, after the artifact. The foreign key from `sub_events.artifact_sha256` is checked as the table owner; 0085 does not `FORCE ROW LEVEL SECURITY`, so that check is not filtered by the SELECT policy.

The PG16 integration test that would execute this path was not run (see below). The conclusion is from the landed SQL and `insert_artifact_tx`, not from a live cluster.

## Per-file reconciliation

Packet behavior that is new on this base was kept: MCP `forge_drive_packet_notify` (path, basename, and sha256 checks, subject-namespaced idempotency, `(subject, project_alias, allowed_kinds)` grants), `/forge/v1/dispatch` with `Forge-Destination: drive.packet.notify` and the `drive-packet.token` scope, `DrivePacketService` (UUIDv5 correlation and sub-event ids, one `KernelStoreRequest::Start` at `VisibilityBoundary::External`, manifest artifact, `release_promotion` head on queue `mac.drive.ingest`, seq=1 node `drive.packet_notified`, `FORGE_TASKS` wakeup on `forge.tasks.dispatch.mac-drive-ingest`).

Where the packet rebuilt Slice 2, the landed code won. `kernel_outbox.rs` has no Slice A additions. The landed `PgKernelOutbox` and `KernelOutboxAdapter` already reserve, confirm, and prune any `DeliveryEvent`, including that subject. `Publisher` sets `message_id` from `event.event_id`, and the service sets that id to `sub_event_id`, so `Nats-Msg-Id` is the sub-event id. `forge-event-relay` already steps `PgKernelOutbox` through `step_dual_relays` and prunes confirmed kernel rows every 60 seconds.

| File | Packet | Landed |
| --- | --- | --- |
| `forge-postgres/src/dao/kernel_outbox.rs` | Create `PgKernelOutbox` over `drive_packet::KernelOutboxAdapter`, plus a scripted mac-drive-ingest test that expects `StatementResult::Count`. | Not applied. Slice 2's `PgKernelOutbox` and `kernel::KernelOutboxAdapter` already serve the relay. `StatementResult::Count` is not the landed `StatementResult` (`Affected`). No lines added. |
| `forge-postgres/src/bin/forge-event-relay.rs` | Add a kernel `OutboxRelay`, its retry loop, and a 60-second `prune_confirmed`. | Not applied. The binary already builds `PgKernelOutbox`, steps it in `step_dual_relays`, and prunes it on the 60-second retention pass. |
| `forge-postgres/src/dao/mod.rs` | `pub mod kernel_outbox`. | Not applied. The module is already declared. |
| `forge-postgres/src/lib.rs` | Export `kernel_outbox` and `PgKernelOutbox`, and fold `register_kernel_store` into the crate-root boot use. | Not applied. Those exports already exist. `register_kernel_store` stays on `forge_postgres::boot`. |
| `forge-work/src/drive_packet/relay.rs` | New `KernelOutboxAdapter` (`with_options`). | Applied in the packet commit, deleted in the reconciliation commit. Callers use `kernel::KernelOutboxAdapter` (`with_session_and_clock`). `drive_packet` re-exports that type. |
| `forge-work/src/drive_packet/mod.rs` | `mod relay` and `pub use relay::KernelOutboxAdapter`. | Reconciliation re-exports `crate::kernel::KernelOutboxAdapter` and drops `mod relay`. |
| `forge-work/src/drive_packet/tests.rs` | Relay the mac-drive-ingest wakeup through `KernelOutboxAdapter::with_options`. | Same test, constructor renamed to `with_session_and_clock`. Passed against the landed adapter. |
| `forge-work/src/drive_packet/{api,service,types}.rs` | New codec, `DrivePacketService`, and validators. | Applied. rustfmt-only edits in the reconciliation commit. |
| `forge-work/src/lib.rs` | `pub mod drive_packet`. | Applied. |
| `forge-postgres/src/boot/runner_composition/entrypoints.rs` | `create_drive_packet_service` over `PgKernelStore` at `VisibilityBoundary::External`. | Applied (hunk offset 4). |
| `forge-postgres/src/boot/runner_composition/mod.rs` | Export `create_drive_packet_service`. | Applied. |
| `forge-postgres/tests/drive_packet_slice_a.rs` | PG16 single-transaction, replay, conflict, and `PgKernelOutbox` relay test. | Applied. Uses landed `PgKernelOutbox::new`. Not executed against a cluster (below). |
| `forge-host` runner HTTP, `forge-runner`, and the new `drive_packet` HTTP test | Dispatch front door, header/variant agreement, `drive-packet.token`. | Applied, then three call-site fixes. `dispatch.rs` `handle_connection` (added after `ee58a139`) now passes `drive_packet_token: None`. The HTTP test no longer uses the `uuid` crate: forge-host has no direct `uuid` dependency on `ee58a139` or on this base, and `Cargo.toml` stays unchanged. The temp directory uses pid and nanos. The outbox reserve uses `KernelOutboxAdapter::relay_session()`. |
| `forge-host` `mcp_runner_fixture.rs` | `connect` takes a `DrivePacketDispatchPort` and writes `drive-packet.token`. | Applied. |
| `forge-host` `mcp_branch_controls.rs` | Not in the patch. `connect`'s new argument left this caller (present on `ee58a139`) uncompilable. | Reconciliation passes a `DrivePacketService` over `MemoryKernelStore` at `VisibilityBoundary::External`. |
| `forge-host` `mcp_drive_packet.rs` | PG16 MCP-to-dispatch-to-`PgKernelOutbox` test using `uuid::Uuid`. | Applied, then id checks use `Display` so the file compiles without a `uuid` dependency. |
| `forge-host` offline HTTP tests and `mcp_task_submit.rs` | `drive_packets: None` or fixture wiring. | Applied. |
| `forge-mcp` contract, registry, codec, config, rpc, backends, `db/drive_packet/*` | Tool admission, grants, subject-namespaced idempotency, dispatch body. | Applied. |

## Gates

Toolchain: rustc 1.97.1 (8bab26f4f 2026-07-14), cargo 1.97.1 (c980f4866 2026-06-30).

- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-work --lib` — PASS. `test result: ok. 200 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`. Includes both `drive_packet` tests. After the reconciliation commit those two were run again: `ok. 2 passed`.
- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-work --lib kernel` — PASS. `test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 187 filtered out`. Includes `kernel::slice2_tests::coding_repair_and_review_lifecycle_round_trips_through_outbox_relay`.
- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --lib` — PASS. `test result: ok. 182 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`. `model_route_proofs_reject_non_root_fixtures_cleanly_offline` passed in this run (`... ok`). It was not chased.
- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-host --lib` — the runtime workspace has no `forge-host` package (`package ID specification forge-host did not match any packages`, exit 101). The suite was run from the crate that owns it: `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-host --lib` — PASS. `test result: ok. 84 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`. Includes `drive_packet::load_drive_packet_token_rejects_collisions_with_operator_submit_or_control_credentials` and `drive_packet::canonical_dispatch_admits_drive_packet_token_enforces_scope_and_commits_kernel_outbox`.
- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-mcp --lib` — same workspace mismatch (exit 101). `cargo test --manifest-path src/rust/interfaces/Cargo.toml -p forge-mcp --lib` — PASS. `test result: ok. 12 passed; 0 failed`. Includes `drive_packet_notify_validates_paths_branches_and_projects_dispatch_body`. The `db` feature is off by default, so the grant tests are not in that binary. `cargo test --manifest-path src/rust/interfaces/Cargo.toml -p forge-mcp --features db --lib drive_packet` — PASS. `ok. 4 passed`, including `notifier_enforces_subject_project_and_kind_grants_and_namespaces_idempotency_keys` and `config_requires_canonical_dispatch_url_and_deduplicated_grants`.
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- check-core-layers` — PASS. `Core layer check: 0 error(s)`.
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- audit-postgres-connections` — exit 0. `PostgreSQL connection audit: 1 site(s)` at `forge-postgres/src/io_client/strategies/connection.rs:7` (pre-existing raw connection site; this landing did not add one).

`cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-host --test mcp_task_submit --test offline_host_bins_and_http --test offline_host_workspace_and_http --no-run` compiled after the call-site fixes. Those binaries were not executed.

## PG16 integration

`tests/drive_packet_slice_a.rs` (`drive_packet_slice_a_commits_single_transaction_replays_cleanly_and_relays_outbox_on_pg16`) was compiled with `--features test-support` and the test function returned immediately. Cargo reported `ok. 1 passed` in 0.00s because `pg16_available()` is false. That is not a green cluster run.

Not run. Pod reason: uid is 1000 (not root), `FORGE_REQUIRE_DISPOSABLE_POSTGRES` and `FORGE_DISABLE_DISPOSABLE_POSTGRES` are unset, and `/usr/lib/postgresql/16/bin/initdb` is absent (`/usr/lib/postgresql` does not exist). The same early return covers `mcp_drive_packet.rs`. Muse's RC smoke stage is where these cases belong.

`feature/grok` implementation is `3a5595f6f` on `93abebfd4`. This file is committed on that tip, and the tree is clean after that commit.

Verdict: PASS
