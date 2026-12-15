\set ON_ERROR_STOP on

BEGIN ISOLATION LEVEL READ COMMITTED;
\if :{?forge_schema_preflight}
SET LOCAL lock_timeout = '5s';
\endif

-- Keep this lock key stable across migration versions.
SELECT pg_catalog.pg_advisory_xact_lock(20261111, 1);

CREATE SCHEMA IF NOT EXISTS forge_agent;

CREATE TABLE IF NOT EXISTS forge_agent.schema_migrations (
    version integer PRIMARY KEY CHECK (version > 0),
    name text NOT NULL UNIQUE,
    applied_at timestamptz NOT NULL DEFAULT now()
);

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 1
) AS apply_0001
\gset

\if :apply_0001
\ir migrations/0001_agent.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (1, 'agent');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 2
) AS apply_0002
\gset

\if :apply_0002
\ir migrations/0002_ide_workspace.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (2, 'ide_workspace');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 3
) AS apply_0003
\gset

\if :apply_0003
\ir migrations/0003_ide_chat_history.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (3, 'ide_chat_history');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 4
) AS apply_0004
\gset

\if :apply_0004
\ir migrations/0004_ide_chat_default_expiration.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (4, 'ide_chat_default_expiration');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 5
) AS apply_0005
\gset

\if :apply_0005
\ir migrations/0005_inference_dispatch.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (5, 'inference_dispatch');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 6
) AS apply_0006
\gset

\if :apply_0006
\ir migrations/0006_inference_model_selection.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (6, 'inference_model_selection');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 7
) AS apply_0007
\gset

\if :apply_0007
\ir migrations/0007_ide_mail.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (7, 'ide_mail');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 8
) AS apply_0008
\gset

\if :apply_0008
\ir migrations/0008_mail_archive.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (8, 'mail_archive');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 9
) AS apply_0009
\gset

\if :apply_0009
\ir migrations/0009_coding_admission.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (9, 'coding_admission');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 10
) AS apply_0010
\gset

\if :apply_0010
\ir migrations/0010_coding_execution_and_usage.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (10, 'coding_execution_and_usage');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 11
) AS apply_0011
\gset

\if :apply_0011
\ir migrations/0011_coding_elevated_tool_policy.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (11, 'coding_elevated_tool_policy');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 12
) AS apply_0012
\gset

\if :apply_0012
\ir migrations/0012_coding_progress.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (12, 'coding_progress');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 13
) AS apply_0013
\gset

\if :apply_0013
\ir migrations/0013_coding_task_session_policy.sql
INSERT INTO forge_agent.schema_migrations (version, name)
VALUES (13, 'coding_task_session_policy');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 14
) AS apply_0014
\gset

\if :apply_0014
\ir migrations/0014_coding_plan_workflow.sql
INSERT INTO forge_agent.schema_migrations (version,name) VALUES (14,'coding_plan_workflow');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version = 15
) AS apply_0015
\gset
\if :apply_0015
\ir migrations/0015_coding_feedback_loop.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(15,'coding_feedback_loop');
\endif

SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=16) AS apply_0016
\gset
\if :apply_0016
\ir migrations/0016_coding_autonomous_workflows.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(16,'coding_autonomous_workflows');
\endif

SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=17) AS apply_0017
\gset
\if :apply_0017
\ir migrations/0017_coding_codex_warm_sessions.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(17,'coding_codex_warm_sessions');
\endif

SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=18) AS apply_0018
\gset
\if :apply_0018
\ir migrations/0018_coding_grok_provider.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(18,'coding_grok_provider');
\endif

SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=19) AS apply_0019
\gset
\if :apply_0019
\ir migrations/0019_coding_muse_provider.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(19,'coding_muse_provider');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version=20
) AS apply_0020
\gset
\if :apply_0020
\ir migrations/0020_external_agent_transport.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(20,'external_agent_transport');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version=21
) AS apply_0021
\gset
\if :apply_0021
\ir migrations/0021_coding_event_trace.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(21,'coding_event_trace');
\endif
SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version=22
) AS apply_0022
\gset
\if :apply_0022
\ir migrations/0022_external_workflows.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(22,'external_workflows');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version=23
) AS apply_0023
\gset
\if :apply_0023
\ir migrations/0023_coding_agy_unattended.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(23,'coding_agy_unattended');
\endif

SELECT NOT EXISTS (
    SELECT 1 FROM forge_agent.schema_migrations WHERE version=24
) AS apply_0024
\gset
\if :apply_0024
\ir migrations/0024_native_jenkins_context.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(24,'native_jenkins_context');
\endif

SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=25) AS apply_0025
\gset
\if :apply_0025
\ir migrations/0025_native_delivery_repair.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(25,'native_delivery_repair');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=26) AS apply_0026
\gset
\if :apply_0026
\ir migrations/0026_coding_owner_continuation.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(26,'coding_owner_continuation');
\endif

SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=27) AS apply_0027
\gset
\if :apply_0027
\ir migrations/0027_jenkins_events.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(27,'jenkins_events');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=28) AS apply_0028
\gset
\if :apply_0028
\ir migrations/0028_post_merge_verification.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(28,'post_merge_verification');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=29) AS apply_0029
\gset
\if :apply_0029
\ir migrations/0029_delivery_automation.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(29,'delivery_automation');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=30) AS apply_0030
\gset
\if :apply_0030
\ir migrations/0030_agent_wide_retry_policy.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(30,'agent_wide_retry_policy');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=31) AS apply_0031
\gset
\if :apply_0031
\ir migrations/0031_retry_events.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(31,'retry_events');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=32) AS apply_0032
\gset
\if :apply_0032
\ir migrations/0032_observer_retry_lineage.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(32,'observer_retry_lineage');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=33) AS apply_0033
\gset
\if :apply_0033
\ir migrations/0033_superseding_reviews.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(33,'superseding_reviews');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=34) AS apply_0034
\gset
\if :apply_0034
\ir migrations/0034_jenkins_stage_started.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(34,'jenkins_stage_started');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=35) AS apply_0035
\gset
\if :apply_0035
\ir migrations/0035_event_stream_peer_review_diagnostics.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(35,'event_stream_peer_review_diagnostics');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=36) AS apply_0036
\gset
\if :apply_0036
\ir migrations/0036_event_stream_actor_cause.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(36,'event_stream_actor_cause');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=37) AS apply_0037
\gset
\if :apply_0037
\ir migrations/0037_event_stream_jenkins_producer.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(37,'event_stream_jenkins_producer');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=38) AS apply_0038
\gset
\if :apply_0038
\ir migrations/0038_external_plan_approve_override.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(38,'external_plan_approve_override');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=39) AS apply_0039
\gset
\if :apply_0039
\ir migrations/0039_terminal_retry_settlement.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(39,'terminal_retry_settlement');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=40) AS apply_0040
\gset
\if :apply_0040
\ir migrations/0040_provider_author_handoff.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(40,'provider_author_handoff');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=41) AS apply_0041
\gset
\if :apply_0041
\ir migrations/0041_agent_branch_and_cicd_stages.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(41,'agent_branch_and_cicd_stages');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=42) AS apply_0042
\gset
\if :apply_0042
\ir migrations/0042_remove_sql_json_rehash.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(42,'remove_sql_json_rehash');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=43) AS apply_0043
\gset
\if :apply_0043
\ir migrations/0043_remove_delivery_json_rehash.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(43,'remove_delivery_json_rehash');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=44) AS apply_0044
\gset
\if :apply_0044
\ir migrations/0044_identity_catalog.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(44,'identity_catalog');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=45) AS apply_0045
\gset
\if :apply_0045
\ir migrations/0045_typed_renew_progress_deadline.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(45,'typed_renew_progress_deadline');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=46) AS apply_0046
\gset
\if :apply_0046
\ir migrations/0046_failure_cause.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(46,'failure_cause');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=47) AS apply_0047
\gset
\if :apply_0047
\ir migrations/0047_deadline_extension_events.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(47,'deadline_extension_events');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=48) AS apply_0048
\gset
\if :apply_0048
\ir migrations/0048_retry_source_key.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(48,'retry_source_key');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=49) AS apply_0049
\gset
\if :apply_0049
\ir migrations/0049_gate_contract_names.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(49,'gate_contract_names');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=50) AS apply_0050
\gset
\if :apply_0050
\ir migrations/0050_delivery_receipt_source_key.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(50,'delivery_receipt_source_key');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=51) AS apply_0051
\gset
\if :apply_0051
\ir migrations/0051_agent_feature_branches.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(51,'agent_feature_branches');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=52) AS apply_0052
\gset
\if :apply_0052
\ir migrations/0052_continuation_plan_lineage.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(52,'continuation_plan_lineage');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=53) AS apply_0053
\gset
\if :apply_0053
\ir migrations/0053_defect_tasks.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(53,'defect_tasks');
\endif
SELECT NOT EXISTS (SELECT 1 FROM forge_agent.schema_migrations WHERE version=54) AS apply_0054
\gset
\if :apply_0054
\ir migrations/0054_pg_proxy_preparation.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(54,'pg_proxy_preparation');
\endif
-- Migration 55 (pg_proxy_cutover) is NOT applied here. Cutover is an
-- explicitly gated operator step (rollout step 4): it revokes direct
-- writes and rewrites admission, so an ordinary upgrade must never
-- perform it. Apply it only via sql/apply-cutover.sql from
-- src/resources/deploy/mission-control/proxy-cutover.sh, after quiescence
-- verification, credential rotation, and session termination.
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=56) AS apply_0056
\gset
\if :apply_0056
\ir migrations/0056_native_ci_verifier.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(56,'native_ci_verifier');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=57) AS apply_0057
\gset
\if :apply_0057
\ir migrations/0057_pg_proxy_chat_date.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(57,'pg_proxy_chat_date');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=58) AS apply_0058
\gset
\if :apply_0058
\ir migrations/0058_hosted_cleanup_confirmed.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(58,'hosted_cleanup_confirmed');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=59) AS apply_0059
\gset
\if :apply_0059
\ir migrations/0059_native_ci_v4_script_tests.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(59,'native_ci_v4_script_tests');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=60) AS apply_0060
\gset
\if :apply_0060
\ir migrations/0060_main_verification_retry.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(60,'main_verification_retry');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=61) AS apply_0061
\gset
\if :apply_0061
\ir migrations/0061_jetstream_outbox.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(61,'jetstream_outbox');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=62) AS apply_0062
\gset
\if :apply_0062
\ir migrations/0062_workspace_sync.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(62,'workspace_sync');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=63) AS apply_0063
\gset
\if :apply_0063
\ir migrations/0063_workspace_main_target.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(63,'workspace_main_target');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=64) AS apply_0064
\gset
\if :apply_0064
\ir migrations/0064_workspace_merge_wakeups.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(64,'workspace_merge_wakeups');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=65) AS apply_0065
\gset
\if :apply_0065
\ir migrations/0065_workspace_job_admission.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(65,'workspace_job_admission');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=66) AS apply_0066
\gset
\if :apply_0066
\ir migrations/0066_confirmed_dispatch_retention.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(66,'confirmed_dispatch_retention');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=67) AS apply_0067
\gset
\if :apply_0067
\ir migrations/0067_workspace_wakeup_publication.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(67,'workspace_wakeup_publication');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=68) AS apply_0068
\gset
\if :apply_0068
\ir migrations/0068_main_merge_admission.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(68,'main_merge_admission');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=69) AS apply_0069
\gset
\if :apply_0069
\ir migrations/0069_fenced_merge_recovery.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(69,'fenced_merge_recovery');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=70) AS apply_0070
\gset
\if :apply_0070
\ir migrations/0070_expired_merge_observation.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(70,'expired_merge_observation');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=71) AS apply_0071
\gset
\if :apply_0071
\ir migrations/0071_task_delivery_advisories.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(71,'task_delivery_advisories');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=72) AS apply_0072
\gset
\if :apply_0072
\ir migrations/0072_delivery_advisory_replay_lock.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(72,'delivery_advisory_replay_lock');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=73) AS apply_0073
\gset
\if :apply_0073
\ir migrations/0073_runtime_schema_admission.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(73,'runtime_schema_admission');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=74) AS apply_0074
\gset
\if :apply_0074
\ir migrations/0074_workspace_pod_grants.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(74,'workspace_pod_grants');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=75) AS apply_0075
\gset
\if :apply_0075
\ir migrations/0075_workspace_stall_observation.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(75,'workspace_stall_observation');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=76) AS apply_0076
\gset
\if :apply_0076
\ir migrations/0076_workspace_oom_recovery.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(76,'workspace_oom_recovery');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=77) AS apply_0077
\gset
\if :apply_0077
\ir migrations/0077_workspace_lock_successor.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(77,'workspace_lock_successor');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=78) AS apply_0078
\gset
\if :apply_0078
\ir migrations/0078_verified_release_builds.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(78,'verified_release_builds');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=79) AS apply_0079
\gset
\if :apply_0079
\ir migrations/0079_release_ref_promotion.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(79,'release_ref_promotion');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=80) AS apply_0080
\gset
\if :apply_0080
\ir migrations/0080_workspace_verification_inputs.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(80,'workspace_verification_inputs');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=81) AS apply_0081
\gset
\if :apply_0081
\ir migrations/0081_post_merge_root_trace.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(81,'post_merge_root_trace');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=82) AS apply_0082
\gset
\if :apply_0082
\ir migrations/0082_drop_stale_tables.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(82,'drop_stale_tables');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=83) AS apply_0083
\gset
\if :apply_0083
\ir migrations/0083_fsm_event_kernel.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(83,'fsm_event_kernel');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=84) AS apply_0084
\gset
\if :apply_0084
\ir migrations/0084_fsm_kernel_outbox_boundary_rls.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(84,'fsm_kernel_outbox_boundary_rls');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=85) AS apply_0085
\gset
\if :apply_0085
\ir migrations/0085_fsm_kernel_artifact_boundary_rls.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(85,'fsm_kernel_artifact_boundary_rls');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=86) AS apply_0086
\gset
\if :apply_0086
\ir migrations/0086_fsm_kernel_sub_events_artifact_entitlement.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(86,'fsm_kernel_sub_events_artifact_entitlement');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=87) AS apply_0087
\gset
\if :apply_0087
\ir migrations/0087_branch_guardian_and_defects.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(87,'branch_guardian_and_defects');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=88) AS apply_0088
\gset
\if :apply_0088
\ir migrations/0088_workspace_publish_authority.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(88,'workspace_publish_authority');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=89) AS apply_0089
\gset
\if :apply_0089
\ir migrations/0089_workspace_publish_candidate_binding.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(89,'workspace_publish_candidate_binding');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=90) AS apply_0090
\gset
\if :apply_0090
\ir migrations/0090_sdlc_febok_kernel.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(90,'sdlc_febok_kernel');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=91) AS apply_0091
\gset
\if :apply_0091
\ir migrations/0091_work_queue_claiming.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(91,'work_queue_claiming');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=92) AS apply_0092
\gset
\if :apply_0092
\ir migrations/0092_stage1_evidence_authority.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(92,'stage1_evidence_authority');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=93) AS apply_0093
\gset
\if :apply_0093
\ir migrations/0093_native_ci_v4_system_node_package.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(93,'native_ci_v4_system_node_package');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=94) AS apply_0094
\gset
\if :apply_0094
\ir migrations/0094_claim_workspace_order_binding.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(94,'claim_workspace_order_binding');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=95) AS apply_0095
\gset
\if :apply_0095
\ir migrations/0095_external_observation_checkpoint_disambiguation.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(95,'external_observation_checkpoint_disambiguation');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=96) AS apply_0096
\gset
\if :apply_0096
\ir migrations/0096_stage_scoped_policy_binding.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(96,'stage_scoped_policy_binding');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=97) AS apply_0097
\gset
\if :apply_0097
\ir migrations/0097_workspace_claim_reservation.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(97,'workspace_claim_reservation');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=98) AS apply_0098
\gset
\if :apply_0098
\ir migrations/0098_atomic_workspace_claim.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(98,'atomic_workspace_claim');
\endif
SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=99) AS apply_0099
\gset
\if :apply_0099
\ir migrations/0099_workspace_stage1_evidence_observer.sql
INSERT INTO forge_agent.schema_migrations(version,name) VALUES(99,'workspace_stage1_evidence_observer');
\endif
\if :{?forge_schema_preflight}
ROLLBACK;
\else
COMMIT;
\endif
