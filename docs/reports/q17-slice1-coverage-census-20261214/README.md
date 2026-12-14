# Q17 Slice 1 — Coverage Census & BDD Scenario-Receipt Ledger (`1680ea9fa`)

- **Audited commit**: `1680ea9fa2dc50b48c9cada4815d01650e351314`
- **Timestamp (UTC)**: `2026-12-14T03:46:48Z`
- **Coverage metric**: `tracked-source-executable-line-union-v1` (`cargo-llvm-cov 0.9.2`, `--all-features`, `--no-rustc-wrapper`, `PEER_IGNORE`, distinct physical source lines unioned across all 10 peer workspaces)
- **Strict >85% bar**: `213,940 / 258,110` executable lines (`82.8871%`), `44,170` uncovered, `5,454` lines short of `> 85.0%` (`OPEN`)
- **Reconciliation**: `sum(files) == sum(crates) == sum(workspaces) == grand_total` (`true`)
- **Temp root**: `TMPDIR=/var/tmp` (root-owned sticky directory required by `forge-work` cooldown and `forge-mcp` presence ancestor checks)
- **Local PG16 / NATS availability**: PostgreSQL 16 `initdb` (`/usr/lib/postgresql/16/bin/initdb`) and `nats-server` are absent in this container; all 10 workspaces ran with `--all-features` (compiling and running all `test-support`, `test-doubles`, `publication`, `db`, `host`, `driver`, `cook`, `jetstream`, `durable-jobs` targets with zero silently skipped feature suites) and `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`. Every `#[ignore]` case and every `pg_fixture` runtime `SKIP` is explicitly counted and listed below.

## Exact Reproducing Command

```sh
node tools/q17-coverage-ledger.mjs census --out-dir docs/reports/q17-slice1-coverage-census-20261214 --work-dir /workspace/tmp/q17-census-work --jobs 4 --record-failures
```

## 1. Test Execution Totals (1 Pre-Existing Baseline Failure(s) Disclosed, Zero Silently Skipped Feature Suites)

| Workspace | Targets | Libtest Passed | Effective Passed (excl. PG16 SKIP) | Failed | Ignored (`#[ignore]`) | Runtime PG16 Skipped Tests (Skip Events) | Live `FORGE_BDD` Receipts |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `kernel` | 41 | 348 | 348 | 0 | 1 | 0 (0) | 0 |
| `ci` | 16 | 127 | 127 | 0 | 0 | 0 (0) | 14 |
| `ui` | 4 | 52 | 52 | 0 | 0 | 0 (0) | 0 |
| `ide` | 23 | 157 | 157 | 0 | 0 | 0 (0) | 0 |
| `runtime` | 52 | 1130 | 1063 | 0 | 0 | 67 (67) | 0 |
| `game` | 6 | 23 | 23 | 0 | 0 | 0 (0) | 6 |
| `authoring` | 130 | 473 | 469 | 0 | 16 | 4 (9) | 719 |
| `infrastructure` | 75 | 369 | 363 | 0 | 22 | 6 (6) | 20 |
| `interfaces` | 22 | 228 | 227 | 0 | 0 | 1 (1) | 0 |
| `applications` | 35 | 511 | 511 | 1 | 0 | 0 (0) | 26 |
| **Total** | **404** | **3418** | **3340** | **1** | **39** | **78 (83)** | **785** |

### Disclosed Failing Test Cases

- `applications`: `consumer::design_reference_serves_only_the_fixed_documents_and_images`

### Disclosed `#[ignore]` Cases

- `kernel`: `lib::fs::tests::system::protected_publish::concurrent_publication_leaves_one_complete_protected_report (ignored, requires a root runner and a protected TMPDIR)`
- `authoring`: `consumer::peer_layout::full_peer_checkout (ignored, clones the committed repository and runs locked Cargo and Make on ten independent roots)`
- `authoring`: `bdd_agent_proxy_binaries::distribution::a_replacement_bootstraps_from_the_same_assigned_checkout_and_cache (ignored, requires the installed Helm client to resolve both Pod and PVC declarations)`
- `authoring`: `bdd_agent_proxy_binaries::distribution::declarations::agent_owned_claims_cannot_be_mounted_as_the_shared_binary_source (ignored, requires real Helm rendering)`
- `authoring`: `bdd_agent_proxy_binaries::distribution::declarations::every_helm_release_uses_the_shared_rust_image (ignored, protected image execution is separate; this local contract requires the Helm executable)`
- `authoring`: `bdd_jetstream_consumer_bounds::installed_worker::exhausted_delivery_reaches_the_installed_relay_diagnostic (ignored, protected main requires real max-deliver advisories and disposable PostgreSQL 16)`
- `authoring`: `bdd_jetstream_consumer_bounds::installed_worker::post_window_sequences_acknowledge_the_same_committed_event (ignored, protected main requires a real broker duplicate window and disposable PostgreSQL 16)`
- `authoring`: `bdd_jetstream_consumer_bounds::installed_worker::registered_worker_redelivers_and_renews_against_a_real_broker_and_database (ignored, protected main requires a private PostgreSQL 16 cluster and a disposable nats-server)`
- `authoring`: `bdd_node_runtime_mounts::portal_receipts::installed_portal_has_no_writable_path_to_verifier_evidence (ignored, requires offline Helm and Linux user/mount namespaces; make node-runtime-mount-test)`
- `authoring`: `bdd_node_runtime_mounts::rendered_node_release_launch_and_corruption_refusal (ignored, requires Helm, bubblewrap and unprivileged Linux user/mount namespaces)`
- `authoring`: `bdd_schema_rollout_safety::a_migration_cannot_cross_a_live_business_transaction (ignored, protected main requires disposable PostgreSQL 16)`
- `authoring`: `bdd_schema_rollout_safety::admitted_role_sessions_follow_committed_schema_and_abi (ignored, protected main requires disposable PostgreSQL 16)`
- `authoring`: `bdd_schema_rollout_safety::preflight::failed_ddl_is_rolled_back_before_forge_can_advance_the_rollout (ignored, protected main requires disposable PostgreSQL 16)`
- `authoring`: `protected_main_merge_lock::confirmed::confirmed_merge_replay_preserves_one_scoped_request_and_root_event (ignored, protected main requires disposable PostgreSQL 16)`
- `authoring`: `protected_main_merge_lock::confirmed::retry::unusable_evidence_retries_the_same_durable_merge_while_admission_is_held (ignored, protected main requires disposable PostgreSQL 16)`
- `authoring`: `protected_main_merge_lock::retired_owner_cannot_settle_or_notify_after_another_publication_is_admitted (ignored, protected main requires disposable PostgreSQL 16)`
- `authoring`: `protected_planner_rebuild::installed_smoke_command_persists_both_jobs_and_rejects_an_altered_rebuild (ignored, requires the offline Helm executable to render the embedded workload)`
- `infrastructure`: `cargo_target_gc_chart_contract::forge_cargo_target_gc_renders_isolated_per_agent_reaper_cronjob_and_rejects_bad_inputs (ignored, requires helm binary installed on host)`
- `infrastructure`: `github_ingress_chart::github_ingress_renders_isolated_edge_secret_service_deployment_and_network_policy (ignored, requires the installed Helm client)`
- `infrastructure`: `live_k3s_smoke::tier4_live_k3s_smoke_deploy_verify_and_cleanup (ignored, explicit opt-in live k3s cluster smoke (set FORGE_K8S_LIVE_SMOKE=1))`
- `infrastructure`: `no_hardcoded_shas_contract::helm_renders_tag_only_mission_control_releases_without_hardcoded_shas (ignored, requires helm binary installed on host)`
- `infrastructure`: `origin_policy::installed_origins_load_the_declared_public_policy_readonly_and_rotate_on_change (ignored, requires the installed Helm client)`
- `infrastructure`: `owned_pvc_stager_chart::helm_renders_seven_owned_pvcs_database_ro_projection_and_stager_sidecars (ignored, requires helm binary installed on host)`
- `infrastructure`: `pod_hygiene_chart_contract::helm_renders_forge_pod_gc_and_verifies_deployment_and_job_hygiene_limits (ignored, requires helm binary installed on host)`
- `infrastructure`: `protected_jetstream::a_release_service_can_only_pull_and_settle_its_own_durable (ignored, dedicated disposable JetStream in protected main)`
- `infrastructure`: `protected_jetstream::agent_publish_events_follow_scoped_durables_and_broker_source (ignored, dedicated disposable JetStream in protected main)`
- `infrastructure`: `protected_jetstream::exhausted_task_emits_a_durable_advisory_with_its_original_publisher_id (ignored, dedicated disposable JetStream in protected main)`
- `infrastructure`: `protected_jetstream::published_workspace_wakes_fan_out_and_ack_independently (ignored, dedicated disposable JetStream in protected main)`
- `infrastructure`: `rc_smoke_chart_contract::forge_rc_smoke_renders_dual_sidecar_and_db_only_modes_and_rejects_bad_inputs (ignored, requires helm binary installed on host)`
- `infrastructure`: `rc_sql_smoke_chart_contract::helm_renders_rc_sql_smoke_in_offline_cargo_and_prebuilt_binary_modes (ignored, requires helm binary installed on host)`
- `infrastructure`: `release_publisher_chart::helm_renders_publisher_and_preserves_single_role_builds (ignored, requires the installed Helm client)`
- `infrastructure`: `release_subscriber_manifest::rendered_role_credentials_and_namespaces_match_both_sides_of_the_broker_route (ignored, requires the installed Helm client)`
- `infrastructure`: `static_helm_contract::codex_workspace_coverage_mounts_only_its_selected_checkout (ignored, requires helm binary installed on host)`
- `infrastructure`: `static_helm_contract::coverage_job_checks_and_launches_the_same_private_copy (ignored, requires helm binary installed on host)`
- `infrastructure`: `static_helm_contract::tier3_live_helm_cli_contract_check (ignored, requires helm binary installed on host)`
- `infrastructure`: `static_helm_contract::workspace_subscriber_credentials_are_scoped_to_the_declared_durable_consumers (ignored, requires helm binary installed on host)`
- `infrastructure`: `workbench_and_proxy_staging_contract::helm_renders_workbenches_proxy_tool_staging_and_admission_policies (ignored, requires helm binary installed on host)`
- `infrastructure`: `workspace_supervisor_chart::github_observer_renders_tracked_deployment_paired_credentials_and_egress_policy (ignored, requires the installed Helm client)`
- `infrastructure`: `workspace_supervisor_chart::supervisor_renders_one_confined_job_and_grant_destination_per_agent (ignored, requires the installed Helm client)`

### Disclosed Runtime PG16 Skips (`pg_fixture.rs`)

- `runtime`: `lib::boot::runner_composition::runner_author_options_pg_tests::opted_catalog_registers_distinct_author_ids_and_normal_admission_fences_them (forge-postgres/src/boot/runner_composition/tests/runner_author_options.rs:26:9)`
- `runtime`: `lib::boot::runner_composition::runner_repair_pg_tests::actual_private_repair_uses_normal_admission_atomic_lease_and_queued_receipt (forge-postgres/src/boot/runner_composition/tests/runner_repair.rs:24:9)`
- `runtime`: `lib::boot::runner_composition::runner_repair_pg_tests::external_admission_and_context_share_task_transaction (forge-postgres/src/boot/runner_composition/tests/runner_repair.rs:385:9)`
- `runtime`: `lib::boot::runner_composition::runner_workflow_transition_pg_tests::default_grok_assignment_keeps_frozen_roles_with_agy_option_configured (forge-postgres/src/boot/runner_composition/tests/runner_workflow_transition.rs:74:9)`
- `runtime`: `lib::boot::runner_composition::runner_workflow_transition_pg_tests::managed_plan_independent_review_and_implementation_share_one_transaction (forge-postgres/src/boot/runner_composition/tests/runner_workflow_transition.rs:74:9)`
- `runtime`: `lib::boot::runner_composition::runner_workflow_transition_pg_tests::additional_agy_assignment_keeps_frozen_roles_through_independent_reviews (forge-postgres/src/boot/runner_composition/tests/runner_workflow_transition.rs:74:9)`
- `runtime`: `lib::dao::branch_guardian::tests::baseline_promotion_supplies_release_provenance_in_postgres (forge-postgres/src/dao/branch_guardian_tests.rs:412:9)`
- `runtime`: `lib::dao::jetstream_outbox::tests::max_delivery_links_only_a_confirmed_owner_event_and_survives_lost_ack (forge-postgres/src/dao/tests/jetstream_outbox.rs:347:9)`
- `runtime`: `lib::dao::jetstream_outbox::tests::committed_capture_and_receipt_fencing_use_postgresql (forge-postgres/src/dao/tests/jetstream_outbox.rs:63:9)`
- `runtime`: `lib::dao::jetstream_outbox::tests::concurrent_advisory_replay_accepts_only_one_original_event_id (forge-postgres/src/dao/tests/jetstream_outbox.rs:449:9)`
- `runtime`: `lib::dao::jetstream_outbox::tests::jetstream_claim_leases_only_the_task_addressed_by_the_event (forge-postgres/src/dao/tests/jetstream_outbox.rs:176:9)`
- `runtime`: `lib::manager::strategies::delivery::delivery_workers_adapter::scalar_tests::terminal_merge_retry_settlement_decodes_integer_in_its_transaction (forge-postgres/src/manager/strategies/delivery/tests/delivery_workers_adapter_scalar.rs:30:9)`
- `runtime`: `lib::task::proxy::tests::actual_postgres_atomic_audit_scoped_reads_notifications_and_http (forge-postgres/src/task/proxy/tests/integration.rs:148:9)`
- `runtime`: `admin_postgres::native_admin_preserves_schema_changes_composite_keys_and_cascade_protection (forge-postgres/tests/admin_postgres.rs:15:9)`
- `runtime`: `branch_guardian_postgres::kernel_enrollment_is_idempotent_with_zero_drift_and_gates_drive_packet_notify_admission (forge-postgres/tests/branch_guardian_postgres.rs:526:9)`
- `runtime`: `branch_guardian_postgres::pg_guardian_store_exercises_real_0087_claim_settle_excise_defects_and_precheck (forge-postgres/tests/branch_guardian_postgres.rs:111:9)`
- `runtime`: `branch_guardian_postgres::stage_one_denial_and_merge_fact_use_production_transactions (forge-postgres/tests/branch_guardian_postgres.rs:655:9)`
- `runtime`: `branch_published_kernel_postgres::branch_published_commits_to_pg16_kernel_outbox_deduplicates_and_relays (forge-postgres/tests/branch_published_kernel_postgres.rs:61:9)`
- `runtime`: `branch_published_kernel_postgres::publish_order_authority_requires_independent_receipt_and_settles_atomically_in_pg16 (forge-postgres/tests/branch_published_kernel_postgres.rs:148:9)`
- `runtime`: `branch_published_kernel_postgres::production_verification_handoff_records_receipt_admits_publish_and_refuses_unrecorded_in_pg16 (forge-postgres/tests/branch_published_kernel_postgres.rs:632:9)`
- `runtime`: `crud_postgres::native_crud_preserves_owner_scope_revision_and_soft_delete (forge-postgres/tests/crud_postgres.rs:15:9)`
- `runtime`: `defect_dlq_postgres::defect_dlq_claim_lease_expiry_and_settle_against_real_0087_ledger (forge-postgres/tests/defect_dlq_postgres.rs:107:9)`
- `runtime`: `defect_dlq_postgres::qa_defect_rca_round_trips_and_requeues_the_repair (forge-postgres/tests/defect_dlq_postgres.rs:392:9)`
- `runtime`: `delivery_workers_scalar::observed_main_retry_archives_cleanup_and_fences_the_replacement (forge-postgres/tests/delivery_workers_scalar.rs:25:13)`
- `runtime`: `delivery_workers_scalar::observed_main_boolean_calls_preserve_lease_epoch_and_request_replay (forge-postgres/tests/delivery_workers_scalar.rs:25:13)`
- `runtime`: `delivery_workers_scalar::observed_main_retry_can_qualify_a_release_using_its_own_action (forge-postgres/tests/delivery_workers_scalar.rs:25:13)`
- `runtime`: `delivery_workers_scalar::observed_main_retry_can_finish_with_a_bound_build_failure (forge-postgres/tests/delivery_workers_scalar.rs:25:13)`
- `runtime`: `delivery_workers_scalar::ordinary_publisher_availability_decodes_sql_boolean_and_owner_scope (forge-postgres/tests/delivery_workers_scalar.rs:25:13)`
- `runtime`: `delivery_workers_scalar::post_merge_boolean_calls_bind_integer_epoch_and_fence_old_lease (forge-postgres/tests/delivery_workers_scalar.rs:25:13)`
- `runtime`: `delivery_workers_scalar::unstarted_release_boolean_calls_keep_revocation_and_epoch_fences (forge-postgres/tests/delivery_workers_scalar.rs:25:13)`
- `runtime`: `drive_packet_slice_a::drive_packet_slice_a_commits_single_transaction_replays_cleanly_and_relays_outbox_on_pg16 (forge-postgres/tests/drive_packet_slice_a.rs:91:9)`
- `runtime`: `drive_packet_slice_b::drive_packet_slice_b_claims_executes_pushes_main_and_relays_workspace_wake_on_pg16 (forge-postgres/tests/drive_packet_slice_b.rs:116:9)`
- `runtime`: `external_delivery::external_delivery_claim_renew_checkpoint_and_replay_use_scoped_role (forge-postgres/tests/external_delivery.rs:14:9)`
- `runtime`: `kernel_round2_postgres::round2_item_b_overlong_mirror_reconciles_down_and_publish_and_review_finish_recover_on_pg16 (forge-postgres/tests/kernel_round2_postgres.rs:27:9)`
- `runtime`: `kernel_round2_postgres::round2_item_d_direct_sql_sub_events_insert_enforces_artifact_entitlement_on_pg16 (forge-postgres/tests/kernel_round2_postgres.rs:367:9)`
- `runtime`: `kernel_round2_visibility_postgres::round2_item_c_cancel_with_external_alias_keeps_internal_head_and_artifacts_invisible_externally_on_pg16 (forge-postgres/tests/kernel_round2_visibility_postgres.rs:334:9)`
- `runtime`: `kernel_round2_visibility_postgres::round2_item_a_contrary_internal_alias_cannot_suppress_pinned_external_classification_on_pg16 (forge-postgres/tests/kernel_round2_visibility_postgres.rs:24:9)`
- `runtime`: `kernel_round3_postgres::round3_b1_publish_and_review_finish_recovery_interleaved_renewal_on_pg16 (forge-postgres/tests/kernel_round3_postgres.rs:272:9)`
- `runtime`: `kernel_round3_postgres::round3_b2_requeued_mirrors_with_retained_claim_history_recover_on_pg16 (forge-postgres/tests/kernel_round3_postgres.rs:556:9)`
- `runtime`: `kernel_slice2_dual_write::coding_worker_review_and_kernel_outbox_relay_dual_write_atomically_on_pg16 (forge-postgres/tests/kernel_slice2_dual_write.rs:78:9)`
- `runtime`: `kernel_slice2_dual_write::pre_slice2_external_task_review_claim_and_retired_profile_are_visible_to_external_timeline_on_pg16 (forge-postgres/tests/kernel_slice2_dual_write.rs:537:9)`
- `runtime`: `kernel_store_postgres::pg_kernel_store_executes_lifecycle_rls_isolation_outbox_pruning_and_append_only_acls (forge-postgres/tests/kernel_store_postgres.rs:49:9)`
- `runtime`: `kernel_store_postgres::pg_kernel_store_enforces_outbox_boundary_rls_lost_claim_replay_and_usage_check (forge-postgres/tests/kernel_store_postgres.rs:283:9)`
- `runtime`: `kernel_store_postgres::pg_kernel_store_rejects_unentitled_artifact_reference_across_boundaries_on_pg16 (forge-postgres/tests/kernel_store_postgres.rs:488:9)`
- `runtime`: `kernel_store_postgres::pg_kernel_start_admits_on_conflict_artifact_insert_for_scoped_owner (forge-postgres/tests/kernel_store_postgres.rs:662:9)`
- `runtime`: `main_merge_admission::deadline_observer_keeps_the_project_until_a_changed_main_is_independently_registered (forge-postgres/tests/../../../tests/support/main_merge_pg.rs:49:13)`
- `runtime`: `main_merge_admission::completed_orphan_retains_the_original_receipt_when_main_verification_is_recovered (forge-postgres/tests/../../../tests/support/main_merge_pg.rs:49:13)`
- `runtime`: `main_merge_admission::expired_write_is_observed_without_reopening_execution_and_settles_once_under_the_root (forge-postgres/tests/../../../tests/support/main_merge_pg.rs:49:13)`
- `runtime`: `main_merge_admission::native_reconciliation_and_concurrent_external_claims_share_the_project_reservation (forge-postgres/tests/../../../tests/support/main_merge_pg.rs:49:13)`
- `runtime`: `main_merge_admission::pending_main_denies_both_roots_and_failed_main_admits_only_its_recorded_repair (forge-postgres/tests/../../../tests/support/main_merge_pg.rs:49:13)`
- `runtime`: `main_merge_admission::release_work_queue_does_not_unlock_main_until_the_observed_delta_is_persisted (forge-postgres/tests/../../../tests/support/main_merge_pg.rs:49:13)`
- `runtime`: `main_merge_admission::mixed_workers_and_main_holds_fence_reobservation_before_the_same_action_can_write (forge-postgres/tests/../../../tests/support/main_merge_pg.rs:49:13)`
- `runtime`: `native_ci_v4::hosted_cleanup_confirmed_enforced_by_m58 (forge-postgres/tests/native_ci_v4.rs:194:9)`
- `runtime`: `native_ci_v4::native_v4_and_historical_main_receipts_require_their_actual_closed_commands (forge-postgres/tests/native_ci_v4.rs:58:9)`
- `runtime`: `pg_fixture_smoke::cluster_applies_schema_and_grants (forge-postgres/tests/pg_fixture_smoke.rs:15:17)`
- `runtime`: `rc_external_sql_and_saga::rc_driver_and_memory_consumer_harness_pass_on_local_disposable_pg16 (forge-postgres/tests/rc_external_sql_and_saga.rs:451:9)`
- `runtime`: `schema_rollout::live_m59_with_muse_events_and_m55_upgrades_cleanly_through_head_and_verifies (forge-postgres/tests/schema_rollout.rs:336:9)`
- `runtime`: `schema_rollout::migration_0090_upgrades_from_0089_and_enforces_sdlc_febok_invariants (forge-postgres/tests/schema_rollout.rs:496:9)`
- `runtime`: `schema_rollout::migration_0082_drops_stale_tables_from_scratch_and_idempotently (forge-postgres/tests/schema_rollout.rs:266:9)`
- `runtime`: `schema_rollout::migration_0091_upgrades_from_0090_and_enforces_work_queue_invariants (forge-postgres/tests/schema_rollout.rs:1329:9)`
- `runtime`: `schema_rollout::migration_0094_claim_binding_survives_stage_advance_and_joins_workspace_order_and_job_uid (forge-postgres/tests/schema_rollout.rs:2478:9)`
- `runtime`: `schema_rollout::preflight_rolls_back_and_concurrent_migration_runners_share_one_committed_history (forge-postgres/tests/schema_rollout.rs:72:9)`
- `runtime`: `sdlc_telemetry_postgres::telemetry_0090_views_compute_dora5_toc_gate_dwell_and_rls_via_production_registrars (forge-postgres/tests/sdlc_telemetry_postgres.rs:58:9)`
- `runtime`: `stage1_evidence_authority_postgres::pg16_authenticated_stage1_evidence_authority_enforces_bindings_and_rejects_forgery_and_replay (forge-postgres/tests/stage1_evidence_authority_postgres.rs:61:9)`
- `runtime`: `stage_scoped_policy_postgres::enrolled_policy_follows_coding_admission_through_stage1_decision (forge-postgres/tests/stage_scoped_policy_postgres.rs:76:9)`
- `runtime`: `workspace::existing_tabs_round_trip_with_lease_rotation_and_shared_history_isolation (forge-postgres/tests/workspace.rs:13:9)`
- `runtime`: `workspace_sync::database_serializes_writers_on_an_assigned_claim (forge-postgres/tests/workspace_sync.rs:19:9)`
- `authoring`: `bdd_branch_guardian_pg::slice5_and_slice6_precheck_pass_against_pg_guardian_store (forge-scene/tests/bdd_branch_guardian_pg.rs:51:35)`
- `authoring`: `bdd_branch_guardian_pg::slice4_branch_guardian_feature_passes_against_pg_guardian_store (forge-scene/tests/bdd_branch_guardian_pg.rs:51:35)`
- `authoring`: `bdd_jetstream_consumer_bounds::task_redelivery_bounds_and_durable_inspection (forge-scene/tests/bdd_jetstream_consumer_bounds.rs:267:9)`
- `authoring`: `sdlc_telemetry_pg16::cli_and_mcp_telemetry_views_match_0090_schema_seeded_only_via_production_registrars (forge-scene/tests/sdlc_telemetry_pg16.rs:34:9)`
- `infrastructure`: `src/host/tests/mcp_manager_transaction.rs::authenticated_manager_commits_only_the_permitted_row_and_reports_a_deferred_commit_failure (forge-host/src/host/tests/mcp_manager_transaction.rs:136:9)`
- `infrastructure`: `src/host/tests/mcp_task_submit.rs::mcp_drive_packet::mcp_drive_packet_notify_commits_replays_relays_and_rolls_back_atomically_on_pg16 (forge-host/src/host/tests/support/mcp_drive_packet.rs:53:9)`
- `infrastructure`: `src/host/tests/mcp_task_submit.rs::readonly_control_sagas::postgres_readonly_and_control_contracts_through_authenticated_mcp (forge-host/src/host/tests/support/mcp_readonly_control_sagas.rs:116:9)`
- `infrastructure`: `src/host/tests/mcp_task_submit.rs::authenticated_mcp_submission_commits_one_task_and_one_queued_event (forge-host/src/host/tests/mcp_task_submit.rs:30:9)`
- `infrastructure`: `src/host/tests/mcp_task_submit.rs::readonly_control_sagas::submission::public_submission_commits_replays_and_rolls_back_as_one_transaction (forge-host/src/host/tests/support/mcp_submit_transaction.rs:82:9)`
- `infrastructure`: `src/host/tests/mcp_task_submit.rs::readonly_control_sagas::mcp_database_edge_preserves_read_grants_and_rolls_back_refused_writes (forge-host/src/host/tests/support/mcp_readonly_control_sagas.rs:191:9)`
- `interfaces`: `src/db/tests/mcp_reader.rs::mcp_reader_keeps_exact_values_across_pages_and_database_denies_writes (forge-mcp/src/db/tests/mcp_reader.rs:13:9)`

## 2. Per-Workspace Coverage Table (Against Strict >85% Bar)

| Workspace | Crates | Files | Covered | Total | Uncovered | Line % | Lines Short of >85% | Status |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `runtime` | 4 | 677 | 107,560 | 129,508 | 21,948 | 83.05% | 2,522 | GAP |
| `infrastructure` | 2 | 148 | 24,325 | 31,386 | 7,061 | 77.50% | 2,354 | GAP |
| `authoring` | 4 | 182 | 23,841 | 28,226 | 4,385 | 84.46% | 152 | GAP |
| `applications` | 3 | 136 | 18,719 | 21,417 | 2,698 | 87.40% | 0 | PASS |
| `ci` | 2 | 67 | 9,344 | 11,900 | 2,556 | 78.52% | 772 | GAP |
| `interfaces` | 2 | 99 | 10,149 | 12,064 | 1,915 | 84.13% | 106 | GAP |
| `game` | 3 | 38 | 4,396 | 5,939 | 1,543 | 74.02% | 653 | GAP |
| `kernel` | 5 | 113 | 7,514 | 8,603 | 1,089 | 87.34% | 0 | PASS |
| `ide` | 3 | 55 | 4,530 | 5,104 | 574 | 88.75% | 0 | PASS |
| `ui` | 3 | 20 | 3,562 | 3,963 | 401 | 89.88% | 0 | PASS |
| **Total (Reconciled)** | **31** | **1535** | **213,940** | **258,110** | **44,170** | **82.8871%** | **5,454** | **GAP** |

## 3. Per-Crate Coverage Table (Ranked by Uncovered-Line Count)

| Rank | Crate | Workspace | Files | Covered | Total | Uncovered | Line % | Lines Short of >85% | Status |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 1 | `forge-work` | `runtime` | 439 | 76,509 | 90,547 | 14,038 | 84.50% | 456 | GAP |
| 2 | `forge-postgres` | `runtime` | 186 | 26,783 | 34,140 | 7,357 | 78.45% | 2,237 | GAP |
| 3 | `forge-k8s` | `infrastructure` | 85 | 16,421 | 20,284 | 3,863 | 80.96% | 821 | GAP |
| 4 | `forge-host` | `infrastructure` | 63 | 7,904 | 11,102 | 3,198 | 71.19% | 1,533 | GAP |
| 5 | `forge-repo-tools` | `authoring` | 79 | 16,236 | 19,157 | 2,921 | 84.75% | 48 | GAP |
| 6 | `forge-ci` | `ci` | 54 | 7,756 | 10,015 | 2,259 | 77.44% | 757 | GAP |
| 7 | `forge-mcp` | `interfaces` | 76 | 8,372 | 10,173 | 1,801 | 82.30% | 276 | GAP |
| 8 | `forge-portal-web` | `applications` | 78 | 13,684 | 15,186 | 1,502 | 90.11% | 0 | PASS |
| 9 | `forge-playtest-web` | `game` | 12 | 732 | 1,715 | 983 | 42.68% | 726 | GAP |
| 10 | `forge-doc-tools` | `authoring` | 70 | 4,703 | 5,627 | 924 | 83.58% | 80 | GAP |
| 11 | `forge-studio` | `applications` | 40 | 3,479 | 4,402 | 923 | 79.03% | 263 | GAP |
| 12 | `forge-clients` | `kernel` | 55 | 4,498 | 5,372 | 874 | 83.73% | 69 | GAP |
| 13 | `forge-asset-pipeline` | `game` | 18 | 2,970 | 3,506 | 536 | 84.71% | 11 | GAP |
| 14 | `forge-usage` | `runtime` | 41 | 3,633 | 4,071 | 438 | 89.24% | 0 | PASS |
| 15 | `forge-agent` | `authoring` | 23 | 1,905 | 2,332 | 427 | 81.69% | 78 | GAP |
| 16 | `forge-ide` | `ide` | 32 | 2,965 | 3,361 | 396 | 88.22% | 0 | PASS |
| 17 | `forge-ci-common` | `ci` | 13 | 1,588 | 1,885 | 297 | 84.24% | 15 | GAP |
| 18 | `forge-game-scout` | `applications` | 18 | 1,556 | 1,829 | 273 | 85.07% | 0 | PASS |
| 19 | `forge-web-host` | `ui` | 7 | 1,360 | 1,533 | 173 | 88.71% | 0 | PASS |
| 20 | `forge-remote-https` | `ide` | 16 | 1,375 | 1,546 | 171 | 88.94% | 0 | PASS |
| 21 | `forge-ui-web` | `ui` | 9 | 1,435 | 1,585 | 150 | 90.54% | 0 | PASS |
| 22 | `forge-jobs` | `runtime` | 11 | 635 | 750 | 115 | 84.67% | 3 | GAP |
| 23 | `forge-local` | `interfaces` | 23 | 1,777 | 1,891 | 114 | 93.97% | 0 | PASS |
| 24 | `forge-scene` | `authoring` | 10 | 997 | 1,110 | 113 | 89.82% | 0 | PASS |
| 25 | `forge-macros` | `kernel` | 7 | 305 | 395 | 90 | 77.22% | 31 | GAP |
| 26 | `forge-ui` | `ui` | 4 | 767 | 845 | 78 | 90.77% | 0 | PASS |
| 27 | `forge-template` | `kernel` | 24 | 2,020 | 2,094 | 74 | 96.47% | 0 | PASS |
| 28 | `forge-core` | `kernel` | 18 | 557 | 601 | 44 | 92.68% | 0 | PASS |
| 29 | `forge-game-engine` | `game` | 8 | 694 | 718 | 24 | 96.66% | 0 | PASS |
| 30 | `forge-foundation` | `kernel` | 9 | 134 | 141 | 7 | 95.04% | 0 | PASS |
| 31 | `forge-remote` | `ide` | 7 | 190 | 197 | 7 | 96.45% | 0 | PASS |
| — | **Total (Reconciled)** | **10 workspaces** | **1535** | **213,940** | **258,110** | **44,170** | **82.8871%** | **5,454** | **GAP** |

## 4. Largest File-Level Coverage Gaps (Top 25 by Uncovered Lines)

| Rank | File | Crate | Covered | Total | Uncovered | Line % |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 1 | `src/rust/runtime/forge-postgres/src/boot/rc_db_driver.rs` | `forge-postgres` | 71 | 724 | 653 | 9.81% |
| 2 | `src/rust/runtime/forge-work/publication/src/native_jenkins/run_loop.rs` | `forge-work` | 31 | 581 | 550 | 5.34% |
| 3 | `src/rust/runtime/forge-postgres/src/boot/rc_nats_harness.rs` | `forge-postgres` | 71 | 561 | 490 | 12.66% |
| 4 | `src/rust/game/forge-playtest-web/src/runtime/abi.rs` | `forge-playtest-web` | 0 | 442 | 442 | 0.00% |
| 5 | `src/rust/runtime/forge-postgres/src/boot/rc_consumer_harness.rs` | `forge-postgres` | 215 | 650 | 435 | 33.08% |
| 6 | `src/rust/infrastructure/forge-host/src/host/bin/forge-branch-guardian.rs` | `forge-host` | 256 | 672 | 416 | 38.10% |
| 7 | `src/rust/infrastructure/forge-k8s/src/mac_node/kube_api.rs` | `forge-k8s` | 124 | 539 | 415 | 23.01% |
| 8 | `src/rust/runtime/forge-postgres/src/dao/work_queue.rs` | `forge-postgres` | 699 | 1,080 | 381 | 64.72% |
| 9 | `src/rust/runtime/forge-work/publication/src/native_jenkins/publish.rs` | `forge-work` | 233 | 599 | 366 | 38.90% |
| 10 | `src/rust/ci/forge-ci/src/verifier/bin/forge-ci-cache-clear.rs` | `forge-ci` | 0 | 340 | 340 | 0.00% |
| 11 | `src/rust/interfaces/forge-mcp/src/host/read_client/strategies/postgres.rs` | `forge-mcp` | 15 | 331 | 316 | 4.53% |
| 12 | `src/rust/runtime/forge-postgres/src/boot/rc_db_audit.rs` | `forge-postgres` | 30 | 331 | 301 | 9.06% |
| 13 | `src/rust/runtime/forge-postgres/src/boot/rc_kernel_verifier.rs` | `forge-postgres` | 328 | 628 | 300 | 52.23% |
| 14 | `src/rust/authoring/forge-repo-tools/src/bin/forge-repo/subcmds.rs` | `forge-repo-tools` | 392 | 648 | 256 | 60.49% |
| 15 | `src/rust/ci/forge-ci/src/verifier/host/lifecycle.rs` | `forge-ci` | 459 | 714 | 255 | 64.29% |
| 16 | `src/rust/infrastructure/forge-k8s/src/bin/forge-release-orchestrator.rs` | `forge-k8s` | 0 | 249 | 249 | 0.00% |
| 17 | `src/rust/runtime/forge-work/publication/src/native_ci_proofs/postfix_proof.rs` | `forge-work` | 105 | 349 | 244 | 30.09% |
| 18 | `src/rust/infrastructure/forge-host/src/host/bin/coding_defects.rs` | `forge-host` | 637 | 872 | 235 | 73.05% |
| 19 | `src/rust/runtime/forge-work/worker/src/runner/invocation.rs` | `forge-work` | 399 | 628 | 229 | 63.53% |
| 20 | `src/rust/infrastructure/forge-k8s/src/bin/forge-service-stager.rs` | `forge-k8s` | 108 | 331 | 223 | 32.63% |
| 21 | `src/rust/runtime/forge-work/publication/src/native_jenkins/spool.rs` | `forge-work` | 137 | 356 | 219 | 38.48% |
| 22 | `src/rust/runtime/forge-work/worker/src/worker/engine.rs` | `forge-work` | 381 | 582 | 201 | 65.46% |
| 23 | `src/rust/runtime/forge-work/publication/src/native_jenkins/prepare.rs` | `forge-work` | 278 | 476 | 198 | 58.40% |
| 24 | `src/rust/runtime/forge-postgres/src/dao/kernel_dual_write_worker.rs` | `forge-postgres` | 308 | 499 | 191 | 61.72% |
| 25 | `src/rust/kernel/forge-clients/src/fs/system.rs` | `forge-clients` | 314 | 495 | 181 | 63.43% |

## 5. BDD Scenario-Receipt Ledger Summary

- **Feature files scanned**: `179`
- **Total scenarios**: `982`
- **Bound with live typed `FORGE_BDD` receipt (`bound_typed_receipt`)**: `778`
- **Unbound remainder (`unbound_total`)**: `204`
  - `unbound_historical_incident` (covered by `pinpoint_incidents` regression): `2`
  - `unbound_static_binding_unexecuted` (static `include_str!` binding exists; e.g. `#[ignore]` PG16/Helm/mount or non-BDD test): `77`
  - `unbound_no_binding` (no live receipt and no `include_str!` binding): `125`
- **Reconciliation**: `778 + 204 = 982`
- **Historical baseline note**: Roadmap Q17 quoted the `97c64f3b` checkpoint (`AGENT_WORK.md`: `159` features / `884` scenarios, `691` typed branch receipts, `191` unmatched, `2` historical; Wave 5 `6aefac4e` had `709` bound / `173` unmatched / `2` historical of `884`). At `1680ea9fa`, the tree contains `179` feature files and `982` scenarios; all bound and unbound rows are tracked in [`scenario-ledger.tsv`](scenario-ledger.tsv) and [`unbound-scenarios-by-feature.tsv`](unbound-scenarios-by-feature.tsv).

### Unbound Scenarios by Feature File

| Feature File | Owning Crate | Bound | Unbound | Total | Static Step Binding File(s) |
| --- | --- | ---: | ---: | ---: | --- |
| `src/rust/authoring/forge-scene/features/forge_pipeline_main_verification.feature` | `forge-scene` | 2 | 12 | 14 | `src/rust/authoring/forge-scene/tests/bdd_main_build_selection.rs | src/rust/authoring/forge-scene/tests/main_merge/confirmed.rs` |
| `src/rust/runtime/forge-postgres/features/workspace_sync.feature` | `forge-postgres` | 0 | 11 | 11 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_gateway_source_request_contract.feature` | `forge-scene` | 0 | 10 | 10 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_pipeline_main_recovery.feature` | `forge-scene` | 0 | 10 | 10 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_pipeline_branch_verification.feature` | `forge-scene` | 5 | 9 | 14 | `src/rust/authoring/forge-scene/tests/proxy_git/writer_order.rs | src/rust/ci/forge-ci/src/verifier/host/tests/phases.rs | src/rust/ci/forge-ci/src/verifier/host/tests/workspace.rs` |
| `src/rust/authoring/forge-scene/features/pipeline_branch_stage.feature` | `forge-scene` | 0 | 9 | 9 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_contract_validator.feature` | `forge-scene` | 0 | 8 | 8 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_pipeline_agent_handoff.feature` | `forge-scene` | 0 | 8 | 8 | *(none)* |
| `src/rust/runtime/forge-work/features/workspace_sync.feature` | `forge-work` | 3 | 8 | 11 | `src/rust/infrastructure/forge-host/src/host/workspace/subscription/tests/sagas.rs` |
| `src/rust/authoring/forge-scene/features/forge_pipeline_dead_letter.feature` | `forge-scene` | 0 | 7 | 7 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_pipeline_main_merge_lock.feature` | `forge-scene` | 0 | 7 | 7 | `src/rust/authoring/forge-scene/tests/protected_main_merge_lock.rs` |
| `src/rust/authoring/forge-scene/features/forge_pipeline_plan_review.feature` | `forge-scene` | 0 | 7 | 7 | *(none)* |
| `src/rust/authoring/forge-scene/features/release_orchestration.feature` | `forge-scene` | 0 | 7 | 7 | *(none)* |
| `src/rust/runtime/forge-work/worker/features/workspace_sync.feature` | `forge-work` | 4 | 7 | 11 | `src/rust/infrastructure/forge-host/src/host/workspace/subscription/tests/sagas.rs | src/rust/infrastructure/forge-host/src/host/workspace/supervisor/tests/installed.rs` |
| `src/rust/authoring/forge-scene/features/agent_proxy_workspace_sync.feature` | `forge-scene` | 5 | 6 | 11 | `src/rust/authoring/forge-scene/tests/proxy_git/interrupted_writer.rs | src/rust/authoring/forge-scene/tests/proxy_git/writer_order.rs | src/rust/infrastructure/forge-host/src/host/workspace/supervisor/tests/conflicted_git.rs` |
| `src/rust/authoring/forge-scene/features/forge_pipeline_agent_proxy.feature` | `forge-scene` | 0 | 6 | 6 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_database_retry.feature` | `forge-scene` | 0 | 5 | 5 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_pipeline_release_branch.feature` | `forge-scene` | 3 | 5 | 8 | `src/rust/authoring/forge-scene/tests/bdd_release_source_promotion.rs` |
| `src/rust/authoring/forge-scene/features/pipeline_main_stage.feature` | `forge-scene` | 0 | 5 | 5 | *(none)* |
| `src/rust/authoring/forge-scene/features/pipeline_release_candidate.feature` | `forge-scene` | 0 | 5 | 5 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_jetstream_k3s.feature` | `forge-scene` | 0 | 4 | 4 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_k8s_node_release_staging.feature` | `forge-scene` | 1 | 4 | 5 | `src/rust/authoring/forge-scene/tests/bdd_forge_pipeline_artifacts/node_release.rs | src/rust/authoring/forge-scene/tests/bdd_node_runtime_mounts.rs` |
| `src/rust/authoring/forge-scene/features/forge_postgres_schema_rollout_safety.feature` | `forge-scene` | 0 | 4 | 4 | `src/rust/authoring/forge-scene/tests/bdd_schema_rollout_safety.rs` |
| `src/rust/authoring/forge-scene/features/pipeline_release_gate.feature` | `forge-scene` | 0 | 4 | 4 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_agent_proxies_database.feature` | `forge-scene` | 0 | 3 | 3 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_bridge_database.feature` | `forge-scene` | 0 | 3 | 3 | `src/rust/infrastructure/forge-host/src/host/tests/support/mcp_submit_transaction.rs` |
| `src/rust/authoring/forge-scene/features/forge_edge_jetstream_microservices.feature` | `forge-scene` | 0 | 3 | 3 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_postgres_manager_database.feature` | `forge-scene` | 0 | 3 | 3 | `src/rust/infrastructure/forge-host/src/host/tests/mcp_manager_transaction.rs` |
| `src/rust/authoring/forge-scene/features/agent_proxy_distribution.feature` | `forge-scene` | 6 | 2 | 8 | `src/rust/authoring/forge-scene/tests/proxy_distribution/startup.rs` |
| `src/rust/authoring/forge-scene/features/forge_edge_agent_proxies_ci.feature` | `forge-scene` | 0 | 2 | 2 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_agent_proxies_dead_letter.feature` | `forge-scene` | 0 | 2 | 2 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_ci_database.feature` | `forge-scene` | 0 | 2 | 2 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_client_cloudflare.feature` | `forge-scene` | 0 | 2 | 2 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_cloudflare_connector.feature` | `forge-scene` | 0 | 2 | 2 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_dead_letter_database.feature` | `forge-scene` | 0 | 2 | 2 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_edge_mcp_database.feature` | `forge-scene` | 0 | 2 | 2 | `src/rust/infrastructure/forge-host/src/host/tests/support/mcp_readonly_control_sagas.rs` |
| `src/rust/authoring/forge-scene/features/forge_edge_agent_proxies_workspaces.feature` | `forge-scene` | 1 | 1 | 2 | `src/rust/authoring/forge-scene/tests/proxy_distribution/startup.rs | src/rust/infrastructure/forge-host/src/host/workspace/supervisor/tests/claim_scope.rs` |
| `src/rust/authoring/forge-scene/features/forge_edge_portal_bridge.feature` | `forge-scene` | 1 | 1 | 2 | `src/rust/applications/forge-portal-web/tests/consumer/work/bridge_edge.rs` |
| `src/rust/authoring/forge-scene/features/forge_edge_portal_ci_receipts.feature` | `forge-scene` | 1 | 1 | 2 | `src/rust/applications/forge-portal-web/tests/consumer/work/ci_receipts.rs | src/rust/authoring/forge-scene/tests/node_mounts/portal_receipts.rs` |
| `src/rust/authoring/forge-scene/features/forge_gateway_source_service_flow.feature` | `forge-scene` | 0 | 1 | 1 | *(none)* |
| `src/rust/authoring/forge-scene/features/forge_jetstream_consumer_bounds.feature` | `forge-scene` | 4 | 1 | 5 | `src/rust/authoring/forge-scene/tests/bdd_jetstream_consumer_bounds.rs` |
| `src/rust/authoring/forge-scene/features/forge_k8s_pod_supervisor.feature` | `forge-scene` | 5 | 1 | 6 | `src/rust/authoring/forge-scene/tests/proxy_git/interrupted_writer.rs | src/rust/authoring/forge-scene/tests/workspace_handoff/pod_observations.rs | src/rust/infrastructure/forge-host/src/host/workspace/supervisor/tests/installed.rs` |
| `src/rust/authoring/forge-scene/features/saga_release_cascade.feature` | `forge-scene` | 0 | 1 | 1 | *(none)* |
| `src/rust/authoring/forge-scene/features/saga_revise_resume_deadend.feature` | `forge-scene` | 0 | 1 | 1 | *(none)* |

## 6. Selective Coverage & Receipt Planner Demonstration (`e9c84419`)

- **Planner**: `forge-repo affected (e9c84419 compilation graph)`
- **Changed file**: `src/rust/game/forge-game-engine/src/lib.rs`
- **Selected crates**: `3 / 31` (`forge-game-engine`, `forge-game-scout`, `forge-playtest-web`)
- **Selected workspaces**: `2 / 10` (`applications`, `game`)
- **Skipped transitive modules**: `crate:forge-agent`, `crate:forge-portal-web`, `portal:ui-assets`
- **Test totals**: `59` passed, `0` failed, `0` ignored, `0` runtime skips across `11` targets
- **Selected crate coverage**: `2,982 / 4,262` (`69.97%`), `1,280` uncovered
- **Live `FORGE_BDD` receipts captured**: `9`
- **Artifact**: [`selective-plan-summary.json`](selective-plan-summary.json)

```sh
node tools/q17-coverage-ledger.mjs selective --changed-file src/rust/game/forge-game-engine/src/lib.rs --out-dir docs/reports/q17-slice1-coverage-census-20261214 --work-dir /workspace/tmp/q17-selective-work --jobs 4
```
