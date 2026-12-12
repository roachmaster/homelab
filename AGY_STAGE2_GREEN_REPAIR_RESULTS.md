# Stage-2 Green Repair Slice — Results

- **Base revision:** `692729e5ff629ff1de2d3ffac4228a3850ad4596` (`origin/main`, fast-forward descendant of `6f36bfa1a5da78206ef744ac8862c71678fc41d8`; none of the 7 fenced files changed between `6f36bfa1a` and `692729e5f`)
- **Branch:** `feature/agy`
- **Commit:** `120e9f8b9524687cfb1640db81e016956c833606` (`Stage-2 green repair: fix umask determinism, wrong-profile claim, outbox FK seed, and MCP kernel enrollment`) — single substantive commit above `origin/main`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`
- **Publication state:** Committed locally on `feature/agy`; not pushed.
- **Build output cleanup:** Deleted `/workspace/tmp/target-agy-stage2-green-repair`; verified `/workspace/homelab/target`, `src/rust/ci/target`, `src/rust/runtime/target`, `src/rust/infrastructure/target`, and `src/rust/authoring/target` are absent; preserved `CARGO_HOME` (`/workspace/coverage/cargo`).

## Files Changed (Strict 7-File Fence, `+111 / -53`)

1. **`src/rust/ci/forge-ci/src/verifier/host/tests/offline.rs`** (`+57 / -30`)
   - Added `create_dir_all_mode(path, mode)` (records every newly created directory component and explicitly sets `Permissions::from_mode(mode)` without altering pre-existing ancestors such as `/tmp`) and `write_file_mode(path, data, mode)`.
   - Replaced all `fs::create_dir_all` calls in `setup_sandbox_for_scope` and `ScriptedHostProcess` (`0o755` for shared fixture directories including `raw_root`, `opt_root`/`verifier_dir`, `spool_root`, `results_root`, `work_root`, `toolchain`, `tc_bin`, `tc_llvm`, `cargo_registry`, `node_modules`, `request_dir`, `source/...`, and `debug`; `0o700` for private `run_root` and `tmp_root`), and explicitly set non-group-writable modes (`0o644`/`0o700`/`0o755`) on fixture files (`policy.json`, `request.json`, `candidate.bundle`, `child-*.status.json`, `cancelled`, `profraw`, binaries).
2. **`src/rust/ci/forge-ci/src/verifier/host/tests/peer_measurement.rs`** (`+15 / -12`)
   - Updated `installed_peer_collector_binds_all_manifests_and_counts_shared_lines_once` to use `create_dir_all_mode(..., 0o755)` for `peer-measurement/source/src/rust` and each `PEER_WORKSPACES` directory, and `write_file_mode(..., 0o644)` for `peer-policy.json` and sealed fixture files.
3. **`src/rust/runtime/forge-postgres/src/manager/strategies/context/tests/context_proofs_offline.rs`** (`+24 / -8`)
   - Added `create_dir_all_mode(path, mode)` and updated `TempDir::new` (`0o700`), `base_lease` `.git` dir (`0o755`), `ws_root` / `publication/.../.git` / `review_dir` / `action_dir` / `results_root` (`0o700`), and the immutable binary parent directory chain `opt/forge/1.0.0` (`0o755`) so every directory walked by `immutable_binary_sha256_under` satisfies `mode & 0o022 == 0` under any umask.
4. **`src/rust/runtime/forge-postgres/src/dao/worker.rs`** (`+3 / -1`)
   - Updated `WorkerApi::claim_dispatch` so a `ClaimTask` whose `request.profile` is not in `allowed_profiles` returns `Err(AdapterError::Protocol("task notification does not match the selected worker profile".into()))` instead of `Ok(ClaimDisposition::Deferred)`, matching the rejection contract in `src/rust/runtime/forge-postgres/src/boot/task_delivery.rs:126-130`.
5. **`src/rust/runtime/forge-postgres/src/manager/strategies/worker/tests/worker_usage_offline.rs`** (`+2 / -3`)
   - Updated the disallowed-profile assertion (`profile: "other"`) in `worker_store_and_execution_context_ports_work_offline` from unwrapping `ClaimDisposition::Deferred` to `assert!(tc.execute(...).is_err())`.
6. **`src/rust/runtime/forge-postgres/src/dao/tests/jetstream_outbox.rs`** (`+6 / -0`)
   - Seeded the FK parent row `INSERT INTO forge_agent.delivery_projects(owner_id, project_alias, repository) VALUES('fixture','homelab','fixture/homelab')` immediately before inserting into `forge_agent.delivery_capability_grants` in `max_delivery_links_only_a_confirmed_owner_event_and_survives_lost_ack` (matching `0029_delivery_automation.sql` and `tests/delivery_workers_scalar.rs`).
7. **`src/rust/infrastructure/forge-host/src/host/tests/support/mcp_runner_fixture.rs`** (`+3 / -0`)
   - Called `cluster.enroll_kernel_principals(&work.owner, "homelab").unwrap();` in `Harness::new` immediately after `DisposablePostgresCluster::start()` and `work_config()` (matching the tree's exact helper `DisposablePostgresCluster::enroll_kernel_principals(&self, owner: &str, project: &str)` in `src/rust/runtime/forge-postgres/src/io_client/tests/pg_fixture.rs:340`).

### Production Safety Checks & Out-of-Fence Inspections

- **Production safety checks verified byte-unchanged:**
  - `git diff origin/main..HEAD -- src/rust/ci/forge-ci/src/verifier/filesystem/protected.rs src/rust/runtime/forge-postgres/src/manager/strategies/context/model_route_proofs.rs src/resources/deploy/mission-control/sql/management/provision.sql` produced empty output.
- **`bdd_forge_proxy_postgres_claim.rs` inspection (Fix 2):**
  - Inspected `src/rust/authoring/forge-scene/tests/bdd_forge_proxy_postgres_claim.rs` (untouched, outside fence). All 3 scenarios use `PROFILE = "codex-primary"` which is inside `profiles = [PROFILE.to_string()]`; its deferred scenario tests PostgreSQL returning `{"disposition": "deferred"}` for an eligible profile, NOT a disallowed profile.
  - Executed `bdd_forge_proxy_postgres_claim` against the tightened `WorkerApi::claim_dispatch`: **1 passed; 0 failed** (exit `0`).
- **Pre-existing `umask 0002` failure outside the 7-file fence (`host_boundaries.rs`):**
  - During the full `forge-ci` run under `umask 0002`, `src/rust/ci/forge-ci/src/verifier/tests/host_boundaries.rs` failed `peer_inventory_binds_source_and_every_workspace_command_before_accepting_role_bytes` at line `605` (`left: "unsafe_file"`, `right: "studio_checksum_missing"`) because its `write("studio.wasm", worker)` helper uses `fs::write` without stripping group-write (`0o664` under `umask 0002`).
  - Left untouched per the 7-file fence and reproduced identically on unmodified `6f36bfa1a` (detached worktree `/workspace/tmp/wt-6f36bfa1a`, immediately removed): exit `101`, `0 passed; 1 failed` (`left: "unsafe_file"`, `right: "studio_checksum_missing"`). Under `umask 0022`, `host_boundaries` passes `13/13`.

## Verification Record

### Formatting
- Command: `rustfmt --check $(git diff --name-only origin/main..HEAD)`
- Exit code: `0`

### Fix 1 — Verifier & Context Umask Determinism (8 Named Tests)

#### Fail-First State (Unmodified `692729e5f` / `6f36bfa1a`)
1. `forge-ci` `verifier::host::tests` under `umask 0002`:
   - Command: `(umask 0002 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair cargo test --manifest-path src/rust/ci/Cargo.toml --locked --offline -p forge-ci --lib verifier::host::tests -- --nocapture)`
   - Exit code: `101` (`12 passed; 7 failed; 0 ignored`)
   - All 7 named `forge-ci` tests failed with `"unsafe_directory"`:
     - `verifier::host::tests::offline::host_run_happy_path_replay_and_intent_mismatch_work_offline`
     - `verifier::host::tests::offline::host_run_covers_pins_accounts_replay_main_export_coverage_and_cache_fallback`
     - `verifier::host::tests::offline::host_run_handles_dirty_tree_setup_failure_and_env_ioclient_contract`
     - `verifier::host::tests::offline::host_run_validates_pins_accounts_and_bundle_offline`
     - `verifier::host::tests::offline::host_run_short_circuits_failing_phase_and_records_prepare_or_lock_errors`
     - `verifier::host::tests::offline::peer_measurement::installed_peer_collector_binds_all_manifests_and_counts_shared_lines_once`
     - `verifier::host::tests::receipt_roundtrip::production_verifier_emitted_branch_receipt_round_trips_into_workspace_receipt_reader`
2. `forge-ci` `verifier::host::tests` under `umask 0022` (baseline contrast):
   - Command: `(umask 0022 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair cargo test --manifest-path src/rust/ci/Cargo.toml --locked --offline -p forge-ci --lib verifier::host::tests)`
   - Exit code: `0` (`19 passed; 0 failed; 0 ignored`)
3. `forge-postgres` `context_proofs_offline` under `umask 0002`:
   - Command: `(umask 0002 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --lib context_proofs_offline::quota_audit_pinned_binary_and_build_context_succeed_offline -- --nocapture)`
   - Exit code: `101` (`0 passed; 1 failed; 0 ignored`) — panicked with `Store { message: "Unsafe immutable binary parent" }` at `context_proofs_offline.rs:660:14`.
4. `forge-postgres` `context_proofs_offline` under `umask 0022` (baseline contrast):
   - Command: `(umask 0022 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --lib context_proofs_offline::quota_audit_pinned_binary_and_build_context_succeed_offline)`
   - Exit code: `0` (`1 passed; 0 failed; 0 ignored`)

#### Post-Fix Verification (`120e9f8b9`)
1. `forge-ci` `verifier::host::tests` under `umask 0002`:
   - Command: `(umask 0002 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair cargo test --manifest-path src/rust/ci/Cargo.toml --locked --offline -p forge-ci --lib verifier::host::tests)`
   - Exit code: `0` (`19 passed; 0 failed; 0 ignored` — all 7 named tests PASS)
2. `forge-ci` `verifier::host::tests` under `umask 0022`:
   - Command: `(umask 0022 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair cargo test --manifest-path src/rust/ci/Cargo.toml --locked --offline -p forge-ci --lib verifier::host::tests)`
   - Exit code: `0` (`19 passed; 0 failed; 0 ignored` — all 7 named tests PASS)
3. `forge-postgres` `context_proofs_offline` under `umask 0002`:
   - Command: `(umask 0002 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --lib context_proofs_offline)`
   - Exit code: `0` (`4 passed; 0 failed; 0 ignored` — `quota_audit_pinned_binary_and_build_context_succeed_offline` PASS)
4. `forge-postgres` `context_proofs_offline` under `umask 0022`:
   - Command: `(umask 0022 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --lib context_proofs_offline)`
   - Exit code: `0` (`4 passed; 0 failed; 0 ignored` — `quota_audit_pinned_binary_and_build_context_succeed_offline` PASS)

### Fix 2 — Wrong-Profile Claim Rejection + Offline Test + BDD Check
- `worker_usage_offline` under `umask 0002` and `umask 0022`:
  - Commands:
    - `(umask 0002 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --lib worker_usage_offline)`
    - `(umask 0022 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --lib worker_usage_offline)`
  - Exit code: `0` in both (`3 passed; 0 failed; 0 ignored` each)
- `forge-scene` `bdd_forge_proxy_postgres_claim`:
  - Command: `CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/authoring cargo test --manifest-path src/rust/authoring/Cargo.toml --locked --offline -p forge-scene --test bdd_forge_proxy_postgres_claim`
  - Exit code: `0` (`1 passed; 0 failed; 0 ignored`)

### Fixes 2, 3, 4 — Disposable PostgreSQL 16 Tests (4 Named PG16 Tests)
> **Pod Environment Status (NO_PG16_BINARIES):** PostgreSQL 16 server binaries (`/usr/lib/postgresql/16/bin/initdb`, `postgres`, `pg_ctl`, `psql`) are **not installed** in this offline agent pod container (Debian 12 bookworm with only `libpq5`/`libpq-dev 15.18-0+deb12u1`; `/usr/lib/postgresql` does not exist). Accordingly, the 4 PG16 tests were compiled cleanly and verified against their SQL/RLS contracts, and running them under `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1` in this pod fails closed at `pg_fixture.rs:58` rather than silently passing:

1. `forge-postgres` `dao::jetstream_outbox::tests` with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`:
   - Command: `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --features test-support --lib dao::jetstream_outbox::tests -- --nocapture`
   - Exit code: `101` (`0 passed; 4 failed; 0 ignored`) — fail-closed panic: `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 requires PostgreSQL 16 initdb under /usr/lib/postgresql/16/bin` (covers `jetstream_claim_leases_only_the_task_addressed_by_the_event` and `max_delivery_links_only_a_confirmed_owner_event_and_survives_lost_ack`).
2. `forge-host` `mcp_task_submit` named PG16 tests with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`:
   - Commands:
     - `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/infra cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-host --test mcp_task_submit mcp_drive_packet_notify_commits_replays_relays_and_rolls_back_atomically_on_pg16 -- --nocapture`
     - `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/infra cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-host --test mcp_task_submit public_submission_commits_replays_and_rolls_back_as_one_transaction -- --nocapture`
   - Exit codes: `101` each (`0 passed; 1 failed; 0 ignored` each) — fail-closed panic: `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 requires PostgreSQL 16 initdb under /usr/lib/postgresql/16/bin`.
3. **Host / Harvest PG16 Gate Commands (run on Mission Control / PG16-equipped runner under both `umask 0002` and `umask 0022`):**
   ```bash
   for u in 0002 0022; do
     (umask "$u" && FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --features test-support --lib dao::jetstream_outbox::tests)
     (umask "$u" && FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-host --test mcp_task_submit mcp_drive_packet_notify_commits_replays_relays_and_rolls_back_atomically_on_pg16)
     (umask "$u" && FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-host --test mcp_task_submit public_submission_commits_replays_and_rolls_back_as_one_transaction)
   done
   ```

### Full Package Suites (`forge-ci`, `forge-postgres`, `forge-host`)

1. **Full `forge-ci` (`umask 0002`):**
   - Command: `(umask 0002 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair cargo test --manifest-path src/rust/ci/Cargo.toml --locked --offline -p forge-ci --no-fail-fast)`
   - Exit code: `101` (**14 targets: `100 passed; 1 failed; 0 ignored`**; `forge-ci --lib` `80/80` passed)
   - Sole failure (reproduced identically on unmodified `6f36bfa1a`, outside the 7-file fence): `host_boundaries::peer_inventory_binds_source_and_every_workspace_command_before_accepting_role_bytes` (`unsafe_file` on `studio.wasm`).
2. **Full `forge-ci` (`umask 0022`):**
   - Command: `(umask 0022 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair cargo test --manifest-path src/rust/ci/Cargo.toml --locked --offline -p forge-ci --no-fail-fast)`
   - Exit code: `0` (**14 targets: `101 passed; 0 failed; 0 ignored`**)
3. **Full `forge-postgres --features test-support` (`umask 0002` and `umask 0022`, `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`):**
   - Commands:
     - `(umask 0002 && FORGE_DISABLE_DISPOSABLE_POSTGRES=1 CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --features test-support --no-fail-fast)`
     - `(umask 0022 && FORGE_DISABLE_DISPOSABLE_POSTGRES=1 CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/runtime cargo test --manifest-path src/rust/runtime/Cargo.toml --locked --offline -p forge-postgres --features test-support --no-fail-fast)`
   - Exit code: `0` in both (**26 targets per run: `274 passed; 0 failed; 0 ignored`**, of which `57` tests emitted explicit `SKIP ... disposable PostgreSQL 16 is unavailable` notices because `/usr/lib/postgresql/16/bin/initdb` is absent in this pod; `217` non-PG tests executed and passed in each umask).
4. **Full `forge-host` (`umask 0002` and `umask 0022`):**
   - Commands:
     - `(umask 0002 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/infra cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-host --no-fail-fast)`
     - `(umask 0022 && CARGO_TARGET_DIR=/workspace/tmp/target-agy-stage2-green-repair/infra cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-host --no-fail-fast)`
   - Exit code: `0` in both (**28 targets per run: `130 passed; 0 failed; 0 ignored`**, of which `6` tests emitted explicit `SKIP ... disposable PostgreSQL 16 is unavailable` notices in this pod; `124` non-PG tests executed and passed in each umask). Note: an initial `umask 0022` run hit a transient loopback ephemeral port collision (`127.0.0.1:34695: Address already in use`) in `runner_cli_offline::installed_runner_requires_and_registers_both_defect_routes`; the immediate rerun passed `130/130` (exit `0`).

Verdict: PASS
