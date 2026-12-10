# Drive packet automation Slice B on feature/grok

## Starting point

No Slice B results file existed, so there was no Verdict line to delete. The working tree started clean, detached at `origin/main`. `feature/grok` was `87e0bd2ab9b45ace41f207711de2fe0fd58c18c2`.

Slice A is in that tip's history, so this job was not blocked:

- Packet: `2f522f6d35d23a29480ad6e79a6339f39ba708cf` `Land Drive packet automation Slice A on current main.`
- Reconciliation: `3a5595f6f8113fb6465b34786377001d977edad0` `Route Drive packet relay through the landed Slice 2 outbox.`
- Parent of the Slice A packet: `93abebfd4be9c6ad0bf6a37fa3ef4c162d165ca1`

Commits after `3a5595f6f` before this job only append to `GROK_DRIVE_PACKET_SLICE_A_RESULTS.md`.

## Digest

- Path: `/workspace/home/forge-drive-packet-automation-slice-b-on-slice-a.patch`
- Bytes: 199313
- SHA-256: `acd820cc50266825297fb2fce54b9e34e2fe9bc9b64435ceee6f218e35c5187f` (matches)
- 30 files. Authored against the raw Slice A tree. `git apply` landed 26 files cleanly and rejected four hunks.

`schema_admission.rs` is untouched. `pub(crate) const REQUIRED_MIGRATION: i32 = 83;`
`87e0bd2ab..HEAD` contains no SQL, migration, `Cargo.lock`, or `schema_admission.rs` change. The only config-surface change is `task_pools` gaining `mac-drive-ingest` in `forge-jetstream-streams.yaml`. `forge-host/Cargo.toml` gains the `forge-mac-drive-worker` bin (required-features `host`).

## Commits

- Packet: `06c04ae0c90172959bfd15b2d897b5f8167d0191` `Land Drive packet automation Slice B on reconciled Slice A.`
- Reconciliation: `8cf69e7028035e407c2e93df54ca255fad68a60c` `Reconcile Slice B with the landed outbox adapter and host APIs.`

The gates below ran on `8cf69e702`. The packet commit records the applied patch, including the rejected `api.rs` context and the pre-reconciliation worker and filesystem client. That commit does not build. The reconciliation commit is the tree the gates ran against.

## Reconciliation

Slice A's decision stands: `drive_packet` does not grow a second outbox adapter. `mod.rs` keeps `pub use crate::kernel::KernelOutboxAdapter` and does not restore `mod relay`. Slice B's settlement modules, claim/settle exports, and `fresh_drive_uuid` / `DrivePacketUuid` are declared on that module. `KernelOutboxAdapter::new` on the landed adapter delegates to `with_session_and_clock`, so the Slice B relay tests call `new` and still publish through `PgKernelOutbox` / `OutboxRelay`.

| File | Packet | Landed |
| --- | --- | --- |
| `drive_packet/mod.rs` | `mod relay` and `pub use relay::KernelOutboxAdapter`, plus settlement modules. | Rejected. Settlement modules and exports added. Adapter re-export stays `crate::kernel::KernelOutboxAdapter`. |
| `drive_packet/api.rs` | Move the unknown-key loop inside `DrivePacketRoute::Notify` and use `ALLOWED_NOTIFY_KEYS`. Claim and settle reject unknown keys in `settlement_codec`. | Hunk rejected because Slice A rustfmt wrapped the object-body error. Same loop now sits in the notify arm. Claim and settle are not filtered by the notify allowlist. |
| `runner/http/tests/drive_packet.rs` | Replace `use uuid::Uuid` with `DrivePacketUuid`. | Not applied. Slice A already removed that import. The file does not name `Uuid`. Left unchanged. |
| `tests/support/mcp_drive_packet.rs` | Same import swap. | Not applied, for the same reason. Left unchanged. |
| `mac_drive/worker.rs` | `run_once` calls `self.client` / `self.execute_and_settle` while `pull_next`'s delivery is live, and the heartbeat closure calls `delivery.progress()`. | rustc 1.97.1 reports E0502. `broker`, `client`, and `executor` are borrowed separately. Ack, bounded `retry_after`, and progress heartbeats are unchanged. |
| `forge-mac-drive-worker.rs` | `SystemFsClient::new(FsConfig::unrestricted())?` | Landed `FsConfig` has no `unrestricted` constructor, and `SystemFsClient::new` returns `Self`. `FsConfig::default()` has `root: None`, so path resolution does not jail the Drive mount, the git mirror, and the scratch worktree. |
| `tests/drive_packet_slice_b.rs` | `create_drive_packet_service(&cfg, agent_pg)` | Landed signature takes `&PgConfig` (the Slice A PG16 test already passes a reference). The call is `create_drive_packet_service(&cfg, &agent_pg)`. `PgKernelOutbox::new(relay_pg)` still takes `PgConfig` by value. |

`DrivePacketService::settle` still writes the terminal transition, the immutable receipt artifact, and a `FORGE_WORKSPACES` / `forge.workspaces.wake` wakeup when `main_updated` is set. `PgKernelOutbox` in `forge-event-relay` is unchanged and drains that wakeup.

Executor invariants, covered by `worker::drive_ingest::tests`:

- `load_and_verify_drive_assets` hashes the primary Drive file and compares it to `manifest.packet_sha256` before `run_plan_flow` or `run_code_flow`. A mismatch returns `packet_sha256_mismatch` and the scripted process records zero calls (`tampered_drive_file_sha256_fails_closed_before_spawning_any_subprocess`). A plan with no target branch also spawns nothing.
- `git apply --check` and `git apply --whitespace=error --index -` receive those verified bytes on stdin (`StdinPolicy::Bytes`). The candidate-test records both apply calls' stdin as the hashed patch.
- Every subprocess is `DriveIngestCommandRequest::to_universal` into `SystemProcessClient` with `EnvPolicy::Cleared` (retain `HOME`, `LANG`, `PATH`, `SSH_AUTH_SOCK`, `TMPDIR`, `USER`). `check-process-exec` is clean.

## Gates

Toolchain: rustc 1.97.1 (8bab26f4f 2026-07-14), cargo 1.97.1 (c980f4866 2026-06-30), at `/usr/local/cargo/bin`.

- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-work --all-features drive_packet` — PASS. Lib filter: `ok. 4 passed; 0 failed; 0 ignored; 0 measured; 675 filtered out`. Both Slice A tests and both `slice_b_tests`.
- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-work --features worker drive_ingest` — PASS. Lib filter: `ok. 4 passed; 0 failed; 426 filtered out`. Plan digest-only, tampered SHA before any spawn, candidate_test stdin apply plus cleared env, pull_request trailers and `main_updated`.
- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-host mac_drive` — the runtime workspace has no `forge-host` package (`package ID specification forge-host did not match any packages`, exit 101). Ran `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-host mac_drive` — PASS. Lib filter: `ok. 2 passed; 0 failed; 84 filtered out` (`config_parser_enforces_strict_json_dispatch_url_and_isolated_paths`, `mac_worker_consumes_jetstream_claims_and_settles_over_http_and_emits_workspace_wake_on_main`).
- `cargo test --manifest-path src/rust/authoring/Cargo.toml -p forge-scene --test bdd_forge_jetstream_provision` — PASS. `ok. 2 passed; 0 failed`. `jetstream_provisioning_uses_scoped_ports` expects `mac-drive-ingest` in `task_pools` and `task_consumers: 8`.
- `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --lib` — PASS. `ok. 182 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`. `model_route_proofs_reject_non_root_fixtures_cleanly_offline` passed (`... ok`). No failure was chased.
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- check-core-layers` — PASS. `Core layer check: 0 error(s)`.
- `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --bin forge-repo -- check-process-exec` — PASS. `Process-exec guard: 0 error(s) (2384 files scanned, 7 allowlisted sites across 6 files)`.

## PG16 integration

Command: `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --features test-support --test drive_packet_slice_a --test drive_packet_slice_b`

Both binaries compiled. Cargo reported `ok. 1 passed` for each in 0.00s. That is not a green cluster run. Each test returns immediately when `pg16_available()` is false, before `DisposablePostgresCluster::start`.

Not run. Pod reason: uid is 1000 (not root), `FORGE_REQUIRE_DISPOSABLE_POSTGRES` and `FORGE_DISABLE_DISPOSABLE_POSTGRES` are unset, and `/usr/lib/postgresql/16/bin/initdb` is absent (`/usr/lib/postgresql` does not exist). `pg16_available()` is false unless initdb exists, the process is not root, and disposable postgres is not disabled.

## Operator runbook

These two steps stay with the operator. This landing does not provision the live broker and does not start the Mac worker.

1. Register the durable consumer. From a host that can see the `cicd` JetStream Service and the admin Secret:

```sh
sudo forge-k8s jetstream-configure --file src/resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

The file's only Slice B change is `task_pools` entry `mac-drive-ingest`. `configure` turns that name into one pull consumer: stream `FORGE_TASKS`, durable name `mac-drive-ingest`, filter subject `forge.tasks.dispatch.mac-drive-ingest`, explicit ack, deliver-all, `max_ack_pending` 32. `task_max_deliver` stays null and `task_max_age_seconds` stays 604800. The report's task-consumer count becomes 8. A repeat confirms the same consumer. An incompatible existing consumer is reported before it is replaced. `retire_empty_task_consumers` is unchanged, so this command does not delete a consumer.

2. Start `forge-mac-drive-worker` on the Mac. The binary reads strict JSON from `--config PATH` or from `FORGE_MAC_DRIVE_WORKER_CONFIG` (1..=65536 bytes). The offline config test's shape is the path contract:

- `dispatch_url`: `http` or `https`, path exactly `/forge/v1/dispatch`, no query. Example `https://runner.homelab.local:18083/forge/v1/dispatch`.
- `credential_file`: absolute path to the `drive-packet.token` secret, 32..=128 hex characters. The HTTP client sends it as `Authorization: Bearer` on `drive.packet.claim` and `drive.packet.settle`. The test uses `/run/secrets/drive-packet.token`.
- `jetstream_url`: `nats://...`. Example `nats://forge-jetstream.cicd.svc.cluster.local:4222`.
- `jetstream_credential_dir`: absolute directory containing `username` and `password`. `username` must be `worker`. The broker pulls stream `FORGE_TASKS`, consumer `mac-drive-ingest`. The test uses `/run/secrets/forge-js-worker`.
- `worker_id`, `drive_mount_root`, `repo_mirror_dir`, `scratch_worktree_root`: absolute paths. The scratch root must not be the mount or the mirror.
- `candidate_test_argv`: 1..=64 arguments.

Defaults when omitted: `lease_ttl_secs` 300, `pull_wait_ms` 1000, `poll_when_idle` false, `git_binary` `git`, `git_remote` `origin`, `plan_commit_subdir` `docs/plans`, `git_timeout_secs` 120, `verify_timeout_secs` 900. `git_timeout_secs` is an accepted key. Unknown keys are rejected.

The worker acks a delivery after a successful settle and again when a redelivery claims `AlreadyTerminal`. `ActiveElsewhere` sends `retry_after` of 10 seconds. Malformed payloads NAK at 30 seconds. Claim and settle failures NAK at 5 seconds. `progress()` runs before the claim and between executor stages.

Verdict: PASS
