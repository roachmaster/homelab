\set ON_ERROR_STOP on

-- Use the migration lock across the grant batches and included scripts.
-- The session lock survives their commits and is released if psql exits on error.
SELECT pg_catalog.pg_advisory_lock(20261111, 1);

BEGIN;
GRANT USAGE ON SCHEMA forge_agent TO forge_agent;
GRANT SELECT, INSERT, UPDATE, DELETE ON
    forge_agent.conversations, forge_agent.runs, forge_agent.messages,
    forge_agent.run_events,
    forge_agent.ide_workspace_tabs
TO forge_agent;
GRANT SELECT, INSERT, UPDATE ON forge_agent.ide_workspace_history, forge_agent.ide_chats TO forge_agent;
GRANT SELECT, INSERT, UPDATE ON forge_agent.coding_tasks TO forge_agent;
GRANT SELECT, INSERT ON forge_agent.coding_events, forge_agent.coding_control_receipts,
    forge_agent.coding_plan_decisions TO forge_agent;
GRANT SELECT ON forge_agent.coding_publications TO forge_agent;
GRANT SELECT ON
    forge_agent.coding_worker_readiness,
    forge_agent.coding_attempts,
    forge_agent.coding_result_chunks,
    forge_agent.coding_reconciliation_receipts,
    forge_agent.coding_provider_usage
TO forge_agent;
GRANT SELECT, INSERT ON forge_agent.coding_usage_refresh_requests TO forge_agent;
GRANT USAGE ON SCHEMA forge_agent_worker_api TO forge_gpu_worker;
GRANT EXECUTE ON FUNCTION
    forge_agent_worker_api.advertise(text, boolean),
    forge_agent_worker_api.next_model(text[]),
    forge_agent_worker_api.claim(text),
    forge_agent_worker_api.renew(uuid, uuid),
    forge_agent_worker_api.publish(uuid, uuid, jsonb)
TO forge_gpu_worker;
GRANT USAGE ON SCHEMA forge_coding_worker_api TO forge_coding_worker;
GRANT EXECUTE ON FUNCTION
    forge_coding_worker_api.advertise(text, uuid, jsonb, jsonb, text),
    forge_coding_worker_api.claim(text, uuid, text[]),
    forge_coding_worker_api.renew(uuid, uuid),
    forge_coding_worker_api.checkpoint(uuid, uuid, text),
    forge_coding_worker_api.report_progress(uuid, uuid, integer, text, text),
    forge_coding_worker_api.read_plan(uuid, uuid),
    forge_coding_worker_api.queue_publication(uuid, uuid, uuid),
    forge_coding_worker_api.append_result(uuid, uuid, integer, text),
    forge_coding_worker_api.publish(uuid, uuid, text, jsonb, jsonb, text, jsonb),
    forge_coding_worker_api.cancellation_requested(uuid, uuid),
    forge_coding_worker_api.begin_usage_poll(text),
    forge_coding_worker_api.next_refresh(),
    forge_coding_worker_api.record_usage(text, bigint, bigint, jsonb),
    forge_coding_worker_api.fail_usage_poll(text, bigint, bigint, text)
TO forge_coding_worker;
-- M36: record_stop gained a cause argument (5-arg); grant it only when
-- migration 36 is applied, so this file stays safe on older schemas
-- where the 4-arg form still holds its historical grant.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=36) AS has_record_stop_cause
\gset
\if :has_record_stop_cause
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.record_stop(uuid, uuid, jsonb, text, text) TO forge_coding_worker;
\endif
GRANT USAGE ON SCHEMA forge_coding_reconciler_api TO forge_coding_reconciler;
GRANT EXECUTE ON FUNCTION
    forge_coding_reconciler_api.expire_leases(),
    forge_coding_reconciler_api.pending_reconciliations(integer),
    forge_coding_reconciler_api.reconcile(uuid, uuid, text, jsonb),
    forge_coding_reconciler_api.publication_claim(text),
    forge_coding_reconciler_api.publication_renew(uuid, uuid),
    forge_coding_reconciler_api.publication_finish(uuid, uuid, text, text, text, text, text)
TO forge_coding_reconciler;
COMMIT;
-- M15: ready owner service and narrowly scoped native parent routines only.
BEGIN;
GRANT SELECT,INSERT ON forge_agent.coding_feedback TO forge_agent;
GRANT SELECT,INSERT,UPDATE ON forge_agent.coding_reviews,forge_agent.coding_review_policy TO forge_agent;
GRANT SELECT,INSERT ON forge_agent.coding_review_budget TO forge_agent;
GRANT SELECT ON forge_agent.coding_hosted_checks TO forge_agent;
GRANT EXECUTE ON FUNCTION forge_agent.coding_make_feedback(uuid,uuid,text,text,jsonb),
 forge_agent.coding_schedule_repair(uuid,uuid),forge_agent.coding_queue_approved_review(uuid) TO forge_agent;
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.read_feedback(uuid,uuid),forge_coding_worker_api.queue_review(uuid,uuid,uuid) TO forge_coding_worker;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.review_claim(text),forge_coding_reconciler_api.review_renew(uuid,uuid),
 forge_coding_reconciler_api.review_finish(uuid,uuid,jsonb),forge_coding_reconciler_api.record_hosted_checks(uuid,text,jsonb) TO forge_coding_reconciler;
COMMIT;

-- M16: coordinator tables stay unavailable to native and publication processes.
BEGIN;
GRANT EXECUTE ON FUNCTION forge_agent.coding_workflow_role_granted(uuid,text,text) TO forge_agent;
GRANT SELECT,INSERT,UPDATE ON forge_agent.coding_workflows,forge_agent.coding_workflow_reviews,forge_agent.coding_workflow_actions TO forge_agent;
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.project_revisions() TO forge_coding_worker;
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.read_review_target(uuid,uuid),forge_coding_worker_api.read_workflow_feedback(uuid,uuid) TO forge_coding_worker;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.merge_claim(text),forge_coding_reconciler_api.merge_renew(uuid,uuid),forge_coding_reconciler_api.merge_intent(uuid,uuid,jsonb),forge_coding_reconciler_api.merge_finish(uuid,uuid,text,jsonb) TO forge_coding_reconciler;
COMMIT;

-- M20: scoped external DB API only.
\ir grant-external-agent.sql

-- M21: scoped trace projection; keep historical fixtures below this marker.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=21) AS has_task_events
\gset
\if :has_task_events
\ir grant-task-events.sql
\endif

-- M22: isolated external workflow coordination, native review and delivery ports.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=22) AS has_external_workflows
\gset
\if :has_external_workflows
\ir grant-external-workflows.sql
\endif

-- M24: narrow native Jenkins identity/status ports; no direct table access.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=24) AS has_native_jenkins
\gset
\if :has_native_jenkins
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.native_ci_status(uuid,text,uuid,uuid),
 forge_coding_reconciler_api.native_ci_context(uuid,uuid,text,uuid,uuid) TO forge_coding_reconciler;
\endif

-- M25: bounded native delivery repair and genuine pre-CI replay only.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=25) AS has_native_delivery
\gset
\if :has_native_delivery
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.native_merge_failure(uuid,uuid,jsonb),
 forge_coding_reconciler_api.native_branch_first_replay(uuid,bigint),
 forge_coding_reconciler_api.native_branch_published(uuid,uuid,jsonb) TO forge_coding_reconciler;
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.read_native_delivery_context(uuid,uuid) TO forge_coding_worker;
\endif

-- M26: role-local owner-continuation capability and scoped fence probe only.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=26) AS has_owner_continuation
\gset
\if :has_owner_continuation
GRANT EXECUTE ON FUNCTION forge_agent.owner_continuation_capability() TO forge_agent;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.owner_continuation_capability(),
 forge_coding_reconciler_api.owner_continuation_fenced(jsonb) TO forge_coding_reconciler;
\endif

-- M28: scoped verification; no direct table or model authority.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=28) AS has_post_merge_verification
\gset
\if :has_post_merge_verification
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.post_merge_available(text),forge_coding_reconciler_api.post_merge_claim(text),
 forge_coding_reconciler_api.post_merge_renew(uuid,integer,uuid),forge_coding_reconciler_api.post_merge_checkpoint(uuid,integer,uuid,jsonb),
 forge_coding_reconciler_api.post_merge_finish(uuid,integer,uuid,text,jsonb,text),
 forge_coding_reconciler_api.post_merge_start_allowed(uuid,integer,uuid) TO forge_coding_reconciler;
\endif

-- M29: typed delivery capabilities and read-only lifecycle projections.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=29) AS has_delivery_automation
\gset
\if :has_delivery_automation
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.delivery_available(text),forge_coding_reconciler_api.delivery_claim(text),
 forge_coding_reconciler_api.delivery_renew(uuid,integer,uuid),forge_coding_reconciler_api.delivery_start_allowed(uuid,integer,uuid),
 forge_coding_reconciler_api.delivery_checkpoint(uuid,integer,uuid,jsonb),forge_coding_reconciler_api.delivery_finish(uuid,integer,uuid,text,jsonb,text),
 forge_coding_reconciler_api.delivery_project_head(text),forge_coding_reconciler_api.delivery_observe(text,text,text,text,text),
 forge_coding_reconciler_api.delivery_release_claim(text),forge_coding_reconciler_api.delivery_release_renew(uuid,integer,uuid),
 forge_coding_reconciler_api.delivery_release_start_allowed(uuid,integer,uuid),
 forge_coding_reconciler_api.delivery_release_checkpoint(uuid,integer,uuid,jsonb),forge_coding_reconciler_api.delivery_release_finish(uuid,integer,uuid,text,jsonb,text) TO forge_coding_reconciler;
GRANT EXECUTE ON FUNCTION forge_agent.delivery_projection(text,uuid),forge_agent.delivery_scope(jsonb),forge_agent.delivery_task_scope(text,uuid),forge_agent.delivery_project_head(text),
 forge_agent.delivery_repair_bind(uuid,integer,uuid,uuid,jsonb),
 forge_agent.delivery_repair_admit(uuid,integer,uuid,text),
 forge_agent.delivery_repair_claim(text),forge_agent.delivery_repair_renew(uuid,integer,uuid),forge_agent.delivery_repair_checkpoint(uuid,integer,uuid,jsonb),forge_agent.delivery_repair_finish(uuid,integer,uuid,text,jsonb,text) TO forge_agent;
\endif

-- Main verification replacement attempts require the M60 store contract.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=60 AND name='main_verification_retry') AS has_main_verification_retry
\gset
\if :has_main_verification_retry
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.main_verification_claim(text,boolean),
 forge_coding_reconciler_api.main_verification_retry(uuid,integer,uuid,jsonb),
 forge_coding_reconciler_api.main_verification_checkpoint(uuid,integer,uuid,jsonb),
 forge_coding_reconciler_api.main_verification_finish(uuid,integer,uuid,text,jsonb,text) TO forge_coding_reconciler;
\endif

-- M39: terminal-scope open retry settlement.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=39) AS has_terminal_retry_settlement
\gset
\if :has_terminal_retry_settlement
GRANT EXECUTE ON FUNCTION forge_agent.retry_event_resolve_open_scope(text,text,uuid) TO forge_agent,forge_coding_reconciler;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.retry_event_resolve_open_scope(text,text,uuid) TO forge_coding_reconciler;
\endif

-- M41: persistent per-agent branch state, exclusive ownership, and CI/CD stage evidence.
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=41) AS has_agent_branch_cicd
\gset
\if :has_agent_branch_cicd
GRANT SELECT ON
    forge_agent.agent_branch_state
TO forge_agent;
GRANT EXECUTE ON FUNCTION
    forge_coding_reconciler_api.task_branch_scope(text, uuid),
    forge_coding_reconciler_api.agent_branch_get(text, text),
    forge_coding_reconciler_api.agent_branch_upsert(text, text, text, text, text, text, timestamptz, text, jsonb, text, uuid, uuid),
    forge_coding_reconciler_api.agent_branch_acquire(text, text, text, text, text, uuid, uuid, uuid, uuid, uuid),
    forge_coding_reconciler_api.agent_branch_verify_owner(text, text, text, uuid, bigint),
    forge_coding_reconciler_api.agent_branch_record_publication(text, text, text, uuid, bigint, text, text, uuid),
    forge_coding_reconciler_api.agent_branch_set_blocker(text, text, text, uuid, bigint, text),
    forge_coding_reconciler_api.agent_branch_release(text, text, text, uuid, bigint, text, boolean, text),
    forge_coding_reconciler_api.agent_branch_reconcilable_reservations(integer),
    forge_coding_reconciler_api.review_claim_for_branch_policy(text),
    forge_coding_reconciler_api.publication_claim_for_branch_policy(text),
    forge_coding_reconciler_api.native_agent_branch_published(uuid, uuid, jsonb),
    forge_coding_reconciler_api.record_jenkins_stage_evidence(jsonb, jsonb)
TO forge_coding_reconciler;
GRANT USAGE ON SCHEMA forge_external_delivery_api TO forge_coding_reconciler;
GRANT EXECUTE ON FUNCTION
    forge_external_delivery_api.agent_branch_acquire(text, text, text, text, text, uuid, uuid, uuid),
    forge_external_delivery_api.agent_branch_verify_owner(text, text, text, uuid, bigint),
    forge_external_delivery_api.agent_branch_upsert(text, text, text, text, text, text, text, timestamptz, text, jsonb, text, uuid, uuid),
    forge_external_delivery_api.agent_branch_release(text, text, text, uuid, bigint, text, boolean, text)
TO forge_coding_reconciler;
\endif

SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=44) AS has_identity_catalog
\gset
\if :has_identity_catalog
GRANT SELECT ON forge_agent.coding_identity_catalog TO forge_agent;
GRANT SELECT,INSERT ON forge_agent.coding_task_identities TO forge_agent;
GRANT EXECUTE ON FUNCTION forge_agent.coding_identity_register(text,text,text,text,jsonb,text) TO forge_agent;
\endif

SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=45) AS has_typed_renew
\gset
\if :has_typed_renew
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.renew_status(uuid,uuid,text) TO forge_coding_worker;
GRANT SELECT ON forge_agent.coding_attempt_deadline_extensions TO forge_agent;
\endif

SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=46) AS has_failure_cause
\gset
\if :has_failure_cause
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.publish_with_cause(uuid,uuid,text,jsonb,jsonb,text,jsonb,text) TO forge_coding_worker;
\endif
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=47) AS has_deadline_extension_events
\gset
\if :has_deadline_extension_events
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.renew_deadline(uuid,uuid,text) TO forge_coding_worker;
\endif
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=83 AND name='fsm_event_kernel') AS has_fsm_event_kernel
\gset
\if :has_fsm_event_kernel
GRANT USAGE ON SCHEMA forge_kernel
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_event_relay, forge_pg_proxy;
GRANT SELECT ON forge_kernel.frozen_policies, forge_kernel.principals, forge_kernel.capability_grants
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT INSERT, UPDATE ON forge_kernel.frozen_policies, forge_kernel.principals, forge_kernel.capability_grants
    TO forge_agent, forge_pg_proxy;
GRANT SELECT, INSERT, UPDATE ON forge_kernel.orchestrations
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT SELECT ON forge_kernel.orchestrations TO forge_event_relay;
GRANT SELECT, INSERT ON forge_kernel.artifacts, forge_kernel.sub_events
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT SELECT ON forge_kernel.sub_events TO forge_event_relay;
GRANT SELECT, INSERT ON forge_kernel.outbox
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT SELECT, UPDATE, DELETE ON forge_kernel.outbox TO forge_event_relay;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA forge_kernel
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_event_relay;
\endif
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=86 AND name='fsm_kernel_sub_events_artifact_entitlement') AS has_fsm_kernel_sub_events_artifact_entitlement
\gset
\if :has_fsm_kernel_sub_events_artifact_entitlement
REVOKE ALL ON TABLE forge_kernel.artifact_tx_proofs FROM PUBLIC;
REVOKE ALL ON FUNCTION forge_kernel._record_artifact_insert_proof() FROM PUBLIC;
REVOKE ALL ON FUNCTION forge_kernel._sub_event_artifact_entitled(text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_artifact_entitled(text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
-- PostgreSQL applies artifacts_boundary_select to the new row of
-- INSERT ... ON CONFLICT DO NOTHING (the conflict check), even when no
-- existing row is present. Migration 0085's SELECT policy is true only
-- after a sub_event links the sha256, which cannot exist until this
-- insert commits, so every content-addressed artifact insert was
-- 42501. The 0086 BEFORE INSERT trigger already records a same-transaction
-- proof; honor that proof here without widening post-commit visibility.
CREATE OR REPLACE FUNCTION forge_kernel._artifact_same_tx_proof(p_sha256 text)
 RETURNS boolean
 LANGUAGE plpgsql
 VOLATILE
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_owner text;
    v_boundary text;
    v_xid xid8;
BEGIN
    IF p_sha256 IS NULL THEN
        RETURN false;
    END IF;
    v_owner := pg_catalog.current_setting('forge.kernel_owner', true);
    v_boundary := pg_catalog.current_setting('forge.kernel_boundary', true);
    v_xid := pg_catalog.pg_current_xact_id_if_assigned();
    IF v_xid IS NULL
       OR v_owner IS NULL
       OR pg_catalog.btrim(v_owner) = ''
       OR v_boundary IS NULL
       OR v_boundary NOT IN ('internal', 'external') THEN
        RETURN false;
    END IF;
    RETURN EXISTS (
        SELECT 1
          FROM forge_kernel.artifact_tx_proofs p
         WHERE p.xact_id = v_xid
           AND p.owner_id = v_owner
           AND p.visibility_boundary = v_boundary
           AND p.sha256 = p_sha256
    );
END;
$fn$;
ALTER FUNCTION forge_kernel._artifact_same_tx_proof(text) OWNER TO forge_agent_owner;
REVOKE ALL ON FUNCTION forge_kernel._artifact_same_tx_proof(text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_kernel._artifact_same_tx_proof(text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
DROP POLICY IF EXISTS artifacts_boundary_select ON forge_kernel.artifacts;
CREATE POLICY artifacts_boundary_select ON forge_kernel.artifacts
    FOR SELECT
    USING (
        EXISTS (
            SELECT 1
              FROM forge_kernel.sub_events se
              JOIN forge_kernel.orchestrations o
                ON o.correlation_id = se.correlation_id
             WHERE se.artifact_sha256 = artifacts.sha256
               AND o.owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
               AND (
                   pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
                   OR (
                       pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                       AND o.visibility_boundary = 'external'
                   )
               )
        )
        OR forge_kernel._artifact_same_tx_proof(artifacts.sha256)
    );
\endif
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=88 AND name='workspace_publish_authority') AS has_workspace_publish_authority
\gset
\if :has_workspace_publish_authority
REVOKE ALL ON TABLE forge_kernel.workspace_publish_receipts FROM PUBLIC;
REVOKE ALL ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text)
    TO forge_agent, forge_coding_reconciler;
REVOKE ALL ON FUNCTION forge_agent.admit_workspace_job(text, text, text, uuid, uuid, text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_agent.admit_workspace_job(text, text, text, uuid, uuid, text, text) TO forge_agent;
REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.verified_publish_receipt(uuid, uuid, uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.verified_publish_receipt(uuid, uuid, uuid)
    TO forge_workspace_supervisor;
REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.record_published(uuid, uuid, uuid, jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.record_published(uuid, uuid, uuid, jsonb)
    TO forge_workspace_supervisor;
GRANT USAGE ON SCHEMA forge_kernel TO forge_workspace_supervisor;
GRANT SELECT, INSERT, UPDATE ON forge_kernel.orchestrations TO forge_workspace_supervisor;
GRANT SELECT, INSERT ON forge_kernel.sub_events, forge_kernel.outbox TO forge_workspace_supervisor;
GRANT USAGE, SELECT ON SEQUENCE forge_kernel.outbox_outbox_seq_seq TO forge_workspace_supervisor;
GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_artifact_entitled(text) TO forge_workspace_supervisor;
\endif
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=89 AND name='workspace_publish_candidate_binding') AS has_workspace_publish_candidate_binding
\gset
\if :has_workspace_publish_candidate_binding
REVOKE ALL ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text, text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text, text, text)
    TO forge_agent, forge_coding_reconciler;
\endif
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=90 AND name='sdlc_febok_kernel') AS has_sdlc_febok_kernel
\gset
\if :has_sdlc_febok_kernel
REVOKE ALL ON TABLE
    forge_kernel.work_items,
    forge_kernel.stage_facts,
    forge_kernel.transition_block_decisions,
    forge_kernel.work_dependencies,
    forge_kernel.defect_taxonomy,
    forge_kernel.defect_rcas,
    forge_kernel.requirement_contracts,
    forge_kernel.comprehension_manifests,
    forge_kernel.work_dependency_satisfaction_v,
    forge_kernel.dora_metrics_v,
    forge_kernel.toc_wip_aging_v,
    forge_kernel.toc_authorization_gate_dwell_v,
    forge_kernel.toc_authorization_gate_summary_v,
    forge_kernel.defect_escape_distribution_v
FROM PUBLIC;
REVOKE ALL ON FUNCTION
    forge_kernel._reject_stage_facts_mutation(),
    forge_kernel._reject_work_dependency_cycle(),
    forge_kernel._validate_defect_rca_codes()
FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON
    forge_kernel.work_items,
    forge_kernel.transition_block_decisions,
    forge_kernel.defect_rcas,
    forge_kernel.requirement_contracts,
    forge_kernel.comprehension_manifests
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;
GRANT SELECT, INSERT, UPDATE, DELETE ON forge_kernel.work_dependencies
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;
GRANT SELECT, INSERT ON forge_kernel.stage_facts
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;
GRANT SELECT ON forge_kernel.defect_taxonomy
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy, forge_event_relay;
GRANT SELECT ON
    forge_kernel.work_items,
    forge_kernel.stage_facts,
    forge_kernel.transition_block_decisions,
    forge_kernel.work_dependencies,
    forge_kernel.defect_rcas,
    forge_kernel.requirement_contracts,
    forge_kernel.comprehension_manifests,
    forge_kernel.work_dependency_satisfaction_v,
    forge_kernel.dora_metrics_v,
    forge_kernel.toc_wip_aging_v,
    forge_kernel.toc_authorization_gate_dwell_v,
    forge_kernel.toc_authorization_gate_summary_v,
    forge_kernel.defect_escape_distribution_v
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy, forge_event_relay;
\endif
SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=91 AND name='work_queue_claiming') AS has_work_queue_claiming
\gset
\if :has_work_queue_claiming
REVOKE ALL ON TABLE forge_kernel.project_claim_sequences FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON forge_kernel.project_claim_sequences
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;
GRANT SELECT ON forge_kernel.project_claim_sequences
    TO forge_event_relay;
\endif

SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=92 AND name='stage1_evidence_authority') AS has_stage1_evidence_authority
\gset
\if :has_stage1_evidence_authority
REVOKE ALL ON TABLE
    forge_kernel.principal_session_bindings,
    forge_kernel.stage1_evidence_tx_proofs,
    forge_kernel.stage1_evidence_attestations
FROM PUBLIC;
REVOKE ALL ON FUNCTION
    forge_kernel._reject_stage1_evidence_attestations_mutation(),
    forge_kernel._sub_event_stage1_authorized(uuid, text),
    forge_kernel._sub_event_actor_session_allowed(text),
    forge_kernel._enforce_sub_event_stage1_authority(),
    forge_kernel.append_stage1_evidence(
        uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
    ),
    forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text),
    forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text)
FROM PUBLIC;
GRANT SELECT ON TABLE forge_kernel.principal_session_bindings
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy;
GRANT SELECT ON TABLE forge_kernel.stage1_evidence_attestations
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy, forge_event_relay;
GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_stage1_authorized(uuid, text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_workspace_supervisor;
GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_actor_session_allowed(text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_workspace_supervisor;
GRANT EXECUTE ON FUNCTION forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text)
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy;
GRANT EXECUTE ON FUNCTION forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text)
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy;
DO $grant_stage1_verifier$
DECLARE
    reader_role text;
BEGIN
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = reader_role) THEN
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON FUNCTION
                    forge_kernel._reject_stage1_evidence_attestations_mutation(),
                    forge_kernel._sub_event_stage1_authorized(uuid, text),
                    forge_kernel._sub_event_actor_session_allowed(text),
                    forge_kernel._enforce_sub_event_stage1_authority(),
                    forge_kernel.append_stage1_evidence(
                        uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
                    ),
                    forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text),
                    forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text)
                 FROM %I',
                reader_role
            );
        END IF;
    END LOOP;
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'forge_ci_verifier') THEN
        GRANT USAGE ON SCHEMA forge_kernel TO forge_ci_verifier;
        GRANT EXECUTE ON FUNCTION forge_kernel.append_stage1_evidence(
            uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
        ) TO forge_ci_verifier;
    END IF;
END;
$grant_stage1_verifier$;
\endif

SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version=94 AND name='claim_workspace_order_binding') AS has_claim_workspace_order_binding
\gset
\if :has_claim_workspace_order_binding
REVOKE ALL ON TABLE forge_kernel.work_claim_workspace_bindings FROM PUBLIC;
REVOKE ALL ON FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation() FROM PUBLIC;
GRANT SELECT, INSERT ON TABLE forge_kernel.work_claim_workspace_bindings
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;
GRANT SELECT ON TABLE forge_kernel.work_claim_workspace_bindings
    TO forge_event_relay;
DO $revoke_claim_binding_readers$
DECLARE
    reader_role text;
BEGIN
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = reader_role) THEN
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation() FROM %I',
                reader_role
            );
        END IF;
    END LOOP;
END;
$revoke_claim_binding_readers$;
\endif
-- M55 cutover: the proxy is the only writer. Re-running this file
-- after cutover must not leave the direct writes above (or the
-- muse_events mutating EXECUTE from grant-external-agent.sql) in
-- place; re-apply the cutover revocation instead.
DO $grant_runner_cutover$
BEGIN
 IF EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=55 AND name='pg_proxy_cutover') THEN
  REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA forge_agent FROM forge_agent, forge_coding_worker, forge_coding_reconciler;
  REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA forge_external_workflow FROM forge_agent, forge_coding_worker, forge_coding_reconciler;
  REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA forge_external_agent FROM forge_agent, forge_coding_worker, forge_coding_reconciler;
  -- M62 workspace_sync is written directly by workspace-control (connecting as
  -- forge_agent) even on post-M55 proxy-cutover databases; verify-workspace-sync.sql
  -- requires SELECT, INSERT, and column-scoped UPDATE (state) on workspace_sync.
  IF EXISTS(
   SELECT FROM forge_agent.schema_migrations WHERE version=62 AND name='workspace_sync'
  ) THEN
   GRANT SELECT, INSERT, UPDATE (state) ON forge_agent.workspace_sync TO forge_agent;
  END IF;
  IF EXISTS(SELECT FROM pg_roles WHERE rolname='muse_events') THEN
   REVOKE EXECUTE ON FUNCTION forge_external_agent_api.advertise(text,text,text) FROM muse_events;
   REVOKE EXECUTE ON FUNCTION forge_external_agent_api.claim(text,text) FROM muse_events;
   REVOKE EXECUTE ON FUNCTION forge_external_agent_api.renew(uuid,integer,uuid) FROM muse_events;
   REVOKE EXECUTE ON FUNCTION forge_external_agent_api.progress(uuid,integer,uuid,text) FROM muse_events;
   REVOKE EXECUTE ON FUNCTION forge_external_agent_api.finish(uuid,integer,uuid,text,text) FROM muse_events;
   REVOKE EXECUTE ON FUNCTION forge_external_agent_api.release(uuid,integer,uuid) FROM muse_events;
   REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA forge_agent FROM muse_events;
   REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA forge_external_workflow FROM muse_events;
   REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA forge_external_agent FROM muse_events;
  END IF;
 END IF;
END;
$grant_runner_cutover$;

-- Live databases with optional reader default privileges (ALTER DEFAULT PRIVILEGES
-- FOR ROLE forge_agent_owner IN SCHEMA forge_agent GRANT SELECT ON TABLES TO
-- muse_events) automatically stamp SELECT onto new forge_agent tables created in
-- migrations 0060..0080 unless explicitly revoked before verify.sql runs.
DO $revoke_post_m59_optional_readers$
DECLARE
 reader_role text;
 internal_rel text;
BEGIN
 FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
  IF pg_catalog.to_regrole(reader_role) IS NOT NULL THEN
   FOREACH internal_rel IN ARRAY ARRAY[
    'forge_agent.main_verification_retries',
    'forge_agent.jetstream_relay_owners',
    'forge_agent.jetstream_outbox',
    'forge_agent.workspace_sync',
    'forge_agent.workspace_main_target',
    'forge_agent.workspace_merge_wakeups',
    'forge_agent.workspace_job_orders',
    'forge_agent.retired_dispatch',
    'forge_agent.main_release_candidates',
    'forge_agent.main_merge_observations',
    'forge_agent.expired_merge_observations',
    'forge_agent.task_delivery_alerts',
    'forge_agent.release_build_orders',
    'forge_agent.release_ref_grants',
    'forge_agent.release_ref_presence',
    'forge_agent.release_ref_attempts',
    'forge_agent.workspace_verification_inputs'
   ] LOOP
    IF pg_catalog.to_regclass(internal_rel) IS NOT NULL THEN
     EXECUTE pg_catalog.format(
      'REVOKE ALL ON TABLE %s FROM %I', internal_rel, reader_role
     );
    END IF;
   END LOOP;
   IF EXISTS (
    SELECT FROM pg_catalog.pg_namespace WHERE nspname = 'forge_kernel'
   ) THEN
    EXECUTE pg_catalog.format(
     'REVOKE ALL ON SCHEMA forge_kernel FROM %I', reader_role
    );
    EXECUTE pg_catalog.format(
     'REVOKE ALL ON ALL TABLES IN SCHEMA forge_kernel FROM %I', reader_role
    );
    EXECUTE pg_catalog.format(
     'REVOKE ALL ON ALL SEQUENCES IN SCHEMA forge_kernel FROM %I', reader_role
    );
   END IF;
  END IF;
 END LOOP;
END;
$revoke_post_m59_optional_readers$;

SELECT pg_catalog.pg_advisory_unlock(20261111, 1);
