# Q12 test-layering results

Baseline `8a923fdb8976a69446f3283c2f3150a0368c39ae` matched the fetched main tip at launch. The three implementation commits are on `feature/codex` for harvest. PostgreSQL migrations 0001–0089, the base image recipe, Gherkin files, and shell scripts have zero diff against the baseline.

## Part A — Mission Control IaC

Changed `src/rust/infrastructure/forge-k8s/tests/iac_alignment_contract.rs` in commit `37fe082a5`.

The baseline stores its 31 Mission Control declarations in `environments/mission-control`. The contract enumerates that tree and also discovers YAML recursively under `overlays` when it exists. Helm 4.3.2 rendered all 27 declarations backed by local, bound charts. The two CLI inputs for JetStream and PostgreSQL grants receive static checks. Native CI's unbound declaration must return its explicit missing-image diagnostic. The PostgreSQL 16 site values and tracked upstream reference render receive static checks because the pinned upstream archive is fetched during deployment and is absent from the checkout.

The normal Forge K8s suite ran both IaC contract tests successfully with zero ignored in that target. Git verifies every full commit ID found in rendered output or source values as a locally available commit object. The scratch checkout produced these expected failures.

| Scratch change | Observed failure | Log |
| --- | --- | --- |
| Set Codex coverage's `sourceRevision` to `cd7192f200000000000000000000000000000000` | Rendered zero-padded commit rejected | `iac-negative-cd7192f2.log` |
| Set it to `59b4e880f043114ea9215da9ef40d420687d3654` | Rendered full-length fabricated commit rejected | `iac-negative-59b4e880.log` |
| Remove the observer release block | Helm required the reviewed main release | `iac-missing-release.log` |
| Emit a legacy binary path from the Mac egress chart | Rendered legacy release path rejected | `iac-legacy-path.log` |
| Add a new YAML file under a scratch `overlays/mission-control` directory with a legacy path | Newly discovered overlay failed the path check | `iac-extra-overlay.log` |
| Exclude Helm from `PATH` | Spawn failure, with an explicit Helm requirement | `iac-no-helm.log` |

## Part B — Feature matrix

Changed `Makefile` in commit `7d38462ad`. The path is `make ci` → `check-deps` → `check-feature-matrix`. Cargo metadata supplies the features. Each row below passed with no default features and with each listed feature enabled individually.

| Crate | Individual features |
| --- | --- |
| `forge-work` | `publication`, `test-doubles`, `worker` |
| `forge-postgres` | `jetstream`, `pg-fixture`, `test-doubles`, `test-support` |
| `forge-host` | `default`, `forge-clients` (Cargo's implicit feature), `hello-service`, `host`, `jetstream`, `portal-release-actor`, `services`, `test-doubles` |
| `forge-k8s` | `default`, `test-doubles` |

All 21 Cargo checks and the existing dependency checks passed in `check-deps-final.log`. The first run completed the matrix but found that the existing offline dependency scan lacked `trybuild`. The repository's `make fetch-locked` target populated the cache and the full rerun exited 0.

## Part C — Disposable PostgreSQL gates

Changed `src/rust/runtime/forge-postgres/src/io_client/tests/pg_fixture.rs` in commit `1fedf6af6`. All 32 guard files use the common fixture. The existing required-mode panic stays at that boundary. Optional mode now writes the test name and call site directly to stderr so libtest capture cannot hide the notice. The test assertions and database setup were preserved.

The host had no PostgreSQL 16 `initdb`. All 66 tests listed below produced a skip notice with both fixture control variables unset, then failed individually with the missing-`initdb` diagnostic when `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`. Three deliberately invoked, normally ignored protected-main merge tests also failed in optional mode because their BDD setup requires a fixture after receiving `None`. They are marked †. No live database was contacted.

Existing seeding defect note. The production handoff test in `branch_published_kernel_postgres.rs` seeds `coding_tasks` and `post_merge_verifications` as the database administrator using direct inserts, which bypasses production enrollment and receipt admission. The shared `main_merge_pg.rs` fixture likewise inserts the task, workflow, and action rows directly. The JetStream BDD fixture and `kernel_round2_visibility_postgres.rs` also insert parent and dependent rows directly. No explicit FK disabling was found. These paths were left as found.

### Guard files and tests verified in both modes

- `src/rust/authoring/forge-scene/tests/bdd_jetstream_consumer_bounds.rs`
  - `task_redelivery_bounds_and_durable_inspection`
- `src/rust/infrastructure/forge-host/src/host/tests/mcp_manager_transaction.rs`
  - `authenticated_manager_commits_only_the_permitted_row_and_reports_a_deferred_commit_failure`
- `src/rust/infrastructure/forge-host/src/host/tests/mcp_task_submit.rs`
  - `authenticated_mcp_submission_commits_one_task_and_one_queued_event`
- `src/rust/infrastructure/forge-host/src/host/tests/support/mcp_drive_packet.rs`
  - `mcp_drive_packet::mcp_drive_packet_notify_commits_replays_relays_and_rolls_back_atomically_on_pg16`
- `src/rust/infrastructure/forge-host/src/host/tests/support/mcp_readonly_control_sagas.rs`
  - `readonly_control_sagas::mcp_database_edge_preserves_read_grants_and_rolls_back_refused_writes`
  - `readonly_control_sagas::postgres_readonly_and_control_contracts_through_authenticated_mcp`
- `src/rust/infrastructure/forge-host/src/host/tests/support/mcp_submit_transaction.rs`
  - `readonly_control_sagas::submission::public_submission_commits_replays_and_rolls_back_as_one_transaction`
- `src/rust/interfaces/forge-mcp/src/db/tests/mcp_reader.rs`
  - `mcp_reader_keeps_exact_values_across_pages_and_database_denies_writes`
- `src/rust/runtime/forge-postgres/src/boot/runner_composition/tests/runner_author_options.rs`
  - `boot::runner_composition::runner_author_options_pg_tests::opted_catalog_registers_distinct_author_ids_and_normal_admission_fences_them`
- `src/rust/runtime/forge-postgres/src/boot/runner_composition/tests/runner_repair.rs`
  - `boot::runner_composition::runner_repair_pg_tests::actual_private_repair_uses_normal_admission_atomic_lease_and_queued_receipt`
  - `boot::runner_composition::runner_repair_pg_tests::external_admission_and_context_share_task_transaction`
- `src/rust/runtime/forge-postgres/src/boot/runner_composition/tests/runner_workflow_transition.rs`
  - `boot::runner_composition::runner_workflow_transition_pg_tests::additional_agy_assignment_keeps_frozen_roles_through_independent_reviews`
  - `boot::runner_composition::runner_workflow_transition_pg_tests::default_grok_assignment_keeps_frozen_roles_with_agy_option_configured`
  - `boot::runner_composition::runner_workflow_transition_pg_tests::managed_plan_independent_review_and_implementation_share_one_transaction`
- `src/rust/runtime/forge-postgres/src/dao/tests/jetstream_outbox.rs`
  - `dao::jetstream_outbox::tests::committed_capture_and_receipt_fencing_use_postgresql`
  - `dao::jetstream_outbox::tests::concurrent_advisory_replay_accepts_only_one_original_event_id`
  - `dao::jetstream_outbox::tests::jetstream_claim_leases_only_the_task_addressed_by_the_event`
  - `dao::jetstream_outbox::tests::max_delivery_links_only_a_confirmed_owner_event_and_survives_lost_ack`
- `src/rust/runtime/forge-postgres/src/manager/strategies/delivery/tests/delivery_workers_adapter_scalar.rs`
  - `manager::strategies::delivery::delivery_workers_adapter::scalar_tests::terminal_merge_retry_settlement_decodes_integer_in_its_transaction`
- `src/rust/runtime/forge-postgres/src/task/proxy/tests/integration.rs`
  - `task::proxy::tests::actual_postgres_atomic_audit_scoped_reads_notifications_and_http`
- `src/rust/runtime/forge-postgres/tests/admin_postgres.rs`
  - `native_admin_preserves_schema_changes_composite_keys_and_cascade_protection`
- `src/rust/runtime/forge-postgres/tests/branch_published_kernel_postgres.rs`
  - `branch_published_commits_to_pg16_kernel_outbox_deduplicates_and_relays`
  - `production_verification_handoff_records_receipt_admits_publish_and_refuses_unrecorded_in_pg16`
  - `publish_order_authority_requires_independent_receipt_and_settles_atomically_in_pg16`
- `src/rust/runtime/forge-postgres/tests/crud_postgres.rs`
  - `native_crud_preserves_owner_scope_revision_and_soft_delete`
- `src/rust/runtime/forge-postgres/tests/delivery_workers_scalar.rs`
  - `observed_main_boolean_calls_preserve_lease_epoch_and_request_replay`
  - `observed_main_retry_archives_cleanup_and_fences_the_replacement`
  - `observed_main_retry_can_finish_with_a_bound_build_failure`
  - `observed_main_retry_can_qualify_a_release_using_its_own_action`
  - `ordinary_publisher_availability_decodes_sql_boolean_and_owner_scope`
  - `post_merge_boolean_calls_bind_integer_epoch_and_fence_old_lease`
  - `unstarted_release_boolean_calls_keep_revocation_and_epoch_fences`
- `src/rust/runtime/forge-postgres/tests/drive_packet_slice_a.rs`
  - `drive_packet_slice_a_commits_single_transaction_replays_cleanly_and_relays_outbox_on_pg16`
- `src/rust/runtime/forge-postgres/tests/drive_packet_slice_b.rs`
  - `drive_packet_slice_b_claims_executes_pushes_main_and_relays_workspace_wake_on_pg16`
- `src/rust/runtime/forge-postgres/tests/external_delivery.rs`
  - `external_delivery_claim_renew_checkpoint_and_replay_use_scoped_role`
- `src/rust/runtime/forge-postgres/tests/kernel_round2_postgres.rs`
  - `round2_item_b_overlong_mirror_reconciles_down_and_publish_and_review_finish_recover_on_pg16`
  - `round2_item_d_direct_sql_sub_events_insert_enforces_artifact_entitlement_on_pg16`
- `src/rust/runtime/forge-postgres/tests/kernel_round2_visibility_postgres.rs`
  - `round2_item_a_contrary_internal_alias_cannot_suppress_pinned_external_classification_on_pg16`
  - `round2_item_c_cancel_with_external_alias_keeps_internal_head_and_artifacts_invisible_externally_on_pg16`
- `src/rust/runtime/forge-postgres/tests/kernel_round3_postgres.rs`
  - `round3_b1_publish_and_review_finish_recovery_interleaved_renewal_on_pg16`
  - `round3_b2_requeued_mirrors_with_retained_claim_history_recover_on_pg16`
- `src/rust/runtime/forge-postgres/tests/kernel_slice2_dual_write.rs`
  - `coding_worker_review_and_kernel_outbox_relay_dual_write_atomically_on_pg16`
  - `pre_slice2_external_task_review_claim_and_retired_profile_are_visible_to_external_timeline_on_pg16`
- `src/rust/runtime/forge-postgres/tests/kernel_store_postgres.rs`
  - `pg_kernel_start_admits_on_conflict_artifact_insert_for_scoped_owner`
  - `pg_kernel_store_enforces_outbox_boundary_rls_lost_claim_replay_and_usage_check`
  - `pg_kernel_store_executes_lifecycle_rls_isolation_outbox_pruning_and_append_only_acls`
  - `pg_kernel_store_rejects_unentitled_artifact_reference_across_boundaries_on_pg16`
- `src/rust/runtime/forge-postgres/tests/native_ci_v4.rs`
  - `hosted_cleanup_confirmed_enforced_by_m58`
  - `native_v4_and_historical_main_receipts_require_their_actual_closed_commands`
- `src/rust/runtime/forge-postgres/tests/pg_fixture_smoke.rs`
  - `cluster_applies_schema_and_grants`
- `src/rust/runtime/forge-postgres/tests/rc_external_sql_and_saga.rs`
  - `rc_driver_and_memory_consumer_harness_pass_on_local_disposable_pg16`
- `src/rust/runtime/forge-postgres/tests/schema_rollout.rs`
  - `live_m59_with_muse_events_and_m55_upgrades_cleanly_through_head_and_verifies`
  - `migration_0082_drops_stale_tables_from_scratch_and_idempotently`
  - `preflight_rolls_back_and_concurrent_migration_runners_share_one_committed_history`
- `src/rust/runtime/forge-postgres/tests/workspace.rs`
  - `existing_tabs_round_trip_with_lease_rotation_and_shared_history_isolation`
- `src/rust/runtime/forge-postgres/tests/workspace_sync.rs`
  - `database_serializes_writers_on_an_assigned_claim`
- `src/rust/tests/support/main_merge_pg.rs`
  - `completed_orphan_retains_the_original_receipt_when_main_verification_is_recovered`
  - `confirmed::confirmed_merge_replay_preserves_one_scoped_request_and_root_event` †
  - `confirmed::retry::unusable_evidence_retries_the_same_durable_merge_while_admission_is_held` †
  - `deadline_observer_keeps_the_project_until_a_changed_main_is_independently_registered`
  - `expired_write_is_observed_without_reopening_execution_and_settles_once_under_the_root`
  - `mixed_workers_and_main_holds_fence_reobservation_before_the_same_action_can_write`
  - `native_reconciliation_and_concurrent_external_claims_share_the_project_reservation`
  - `pending_main_denies_both_roots_and_failed_main_admits_only_its_recorded_repair`
  - `release_work_queue_does_not_unlock_main_until_the_observed_delta_is_persisted`
  - `retired_owner_cannot_settle_or_notify_after_another_publication_is_admitted` †

## Suite verification

Each package ran with Cargo `--all-features --no-fail-fast` using its owning workspace and the locked dependencies. Cargo counts optional early returns as passed. The individual probes above account for those cases separately.

| Crate | Passed | Failed | Ignored | Log |
| --- | ---: | ---: | ---: | --- |
| `forge-k8s` | 175 | 0 | 23 | `final-forge-k8s.log` |
| `forge-host` | 128 | 0 | 0 | `final-forge-host.log` |
| `forge-work` | 768 | 0 | 0 | `candidate-forge-work.log` |
| `forge-postgres` | 268 | 0 | 0 | `candidate-forge-postgres.log` |

There were no final test failures in the four suites. The initial host attempt stopped before running any tests because the local registry lacked `ctrlc` 3.5.2. Fetching the locked dependencies resolved it. The 23 existing Forge K8s ignores in other targets remained in place. Rustfmt checks on the two Rust files and `git diff --check` passed.

Verification logs are under `/workspace/tmp/codex-q12/`. The named required-mode and optional-mode probes are summarized in `pg-final.log`.

Verdict: PASS — The default IaC contract and all 21 feature combinations passed, all 66 disposable-PG cases reported optional skips and failed when required, and the four suites had zero failures.
