-- Migration 0095: Disambiguate PL/pgSQL locals in external_observation_checkpoint.
--
-- Pre-authorized by Leonardo 2026-12-13 (0089 gate standard; Q16 drop reserved as 0096).
-- Additive migration only: migration 0070 stays byte-immutable.
--
-- Migration 0070 declared a PL/pgSQL row variable `w` while aliasing
-- `forge_external_workflow.workflows` as `w` inside the delivery grant query,
-- causing PostgreSQL to raise SQLSTATE 42702 (ambiguous column) at runtime.
-- Hardening: rename EVERY local variable in the function to the `v_*` prefix
-- and preserve the exact signature, SECURITY DEFINER / search_path attributes,
-- grants, and settlement logic.

SET LOCAL ROLE forge_agent_owner;

DO $m95_precheck$
DECLARE
    v_signature text := 'forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb)';
BEGIN
    IF (SELECT encode(sha256(convert_to(prosrc,'UTF8')),'hex') FROM pg_proc WHERE oid=v_signature::regprocedure)
       IS DISTINCT FROM '7bee32bd98cfff7a8b73910c137d3da236f972a11fecd88d7dbdda4f258f923e' THEN
        RAISE EXCEPTION 'M95 predecessor function drift: %', v_signature;
    END IF;
END;
$m95_precheck$;

CREATE OR REPLACE FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(p_id uuid,p_gen integer,p_token uuid,p_result jsonb)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE v_action forge_external_workflow.actions%ROWTYPE; v_workflow forge_external_workflow.workflows%ROWTYPE;
        v_observation forge_agent.expired_merge_observations%ROWTYPE; v_receipt jsonb:=p_result->'receipt'; v_observed_status text:=p_result->>'status';
        v_outcome jsonb:=p_result; v_done boolean:=false; v_root_correlation uuid;
BEGIN
    IF jsonb_typeof(p_result) IS DISTINCT FROM 'object' OR octet_length(p_result::text)>65536
       OR jsonb_typeof(v_receipt) IS DISTINCT FROM 'object' OR v_observed_status IS NULL THEN
        RAISE EXCEPTION 'Invalid merge observation' USING ERRCODE='22023';
    END IF;
    SELECT * INTO STRICT v_action FROM forge_external_workflow.actions WHERE action_id=p_id;
    PERFORM pg_advisory_xact_lock(hashtextextended(v_action.owner_id||E'\n'||v_action.project_alias,2026111901));
    SELECT * INTO STRICT v_action FROM forge_external_workflow.actions WHERE action_id=p_id FOR UPDATE;
    SELECT * INTO v_observation FROM forge_agent.expired_merge_observations WHERE action_id=p_id FOR UPDATE;
    IF NOT FOUND OR (v_observation.observation_generation,v_observation.token,v_observation.observer) IS DISTINCT FROM (p_gen,p_token,session_user) THEN
        RAISE EXCEPTION 'Stale merge observation' USING ERRCODE='P0009';
    END IF;
    IF NOT EXISTS (SELECT FROM forge_external_workflow.delivery_grants g JOIN forge_external_workflow.workflows w
              ON (g.owner_id,g.project_alias)=(w.owner_id,w.project_alias) WHERE w.workflow_id=v_action.workflow_id
              AND g.worker_role=session_user AND g.enabled AND EXISTS (SELECT FROM forge_external_agent.scope_grants s
                WHERE (s.owner_id,s.project_alias,s.profile_alias)=(w.owner_id,w.project_alias,w.author_profile) AND s.enabled)) THEN
        RAISE EXCEPTION 'Merge observation scope revoked' USING ERRCODE='42501';
    END IF;
    IF v_observation.receipt IS NOT NULL THEN
        IF v_observation.receipt IS DISTINCT FROM p_result THEN RAISE EXCEPTION 'Conflicting merge observation replay' USING ERRCODE='P0009'; END IF;
        RETURN v_observation.result;
    END IF;
    PERFORM forge_coding_reconciler_api.external_observation_renew(p_id,p_gen,p_token);
    IF v_observed_status IN ('merged','main_changed') OR (v_observed_status='pending' AND v_receipt ? 'observed_unchanged_main') THEN
        IF (v_receipt->>'workflow_id',v_receipt->>'candidate_commit',v_receipt->>'candidate_tree',v_receipt->>'expected_main',v_receipt->>'merge_commit')
             IS DISTINCT FROM (v_action.workflow_id::text,v_action.intent->>'candidate_commit',v_action.intent->>'candidate_tree',v_action.intent->>'integration_base',v_action.intent->>'candidate_commit')
           OR v_action.intent->>'candidate_commit' IS NULL OR v_action.intent->>'candidate_tree' IS NULL OR v_action.intent->>'integration_base' IS NULL
           OR v_action.intent#>>'{verification,result}' IS DISTINCT FROM 'SUCCESS'
           OR v_action.intent#>'{verification,cleanup_confirmed}' IS DISTINCT FROM 'true'::jsonb
           OR v_action.intent#>>'{verification,candidate_commit}' IS DISTINCT FROM v_action.intent->>'candidate_commit'
           OR v_action.intent#>>'{verification,candidate_tree}' IS DISTINCT FROM v_action.intent->>'candidate_tree'
           OR jsonb_typeof(v_action.intent->'gate_manifest_sha256') IS DISTINCT FROM 'string'
           OR btrim(v_action.intent->>'gate_manifest_sha256')=''
           OR v_action.intent#>>'{verification,gate_manifest_sha256}' IS DISTINCT FROM v_action.intent->>'gate_manifest_sha256' THEN
            RAISE EXCEPTION 'Expired merge observation identity mismatch' USING ERRCODE='22023';
        END IF;
        IF v_observed_status='pending' THEN
            IF v_receipt->>'observed_unchanged_main' IS DISTINCT FROM v_action.intent->>'integration_base'
               OR v_receipt->'observation_generation' IS DISTINCT FROM to_jsonb(p_gen) THEN
                RAISE EXCEPTION 'Unconfirmed merge base' USING ERRCODE='22023';
            END IF;
            -- A delayed original update can still succeed against this unchanged OID.
            -- Preserve the project reservation and the original evidence for re-observation.
            v_outcome:=jsonb_build_object('status','pending','receipt',v_receipt,'summary','Execution expired; the original upstream write remains unconfirmed.');
        ELSIF v_observed_status='main_changed' AND (v_receipt->>'observed_main' IS NULL OR v_receipt->>'observed_main' !~ '^[0-9a-f]{40}$'
              OR v_receipt->>'observed_main' IN (v_action.intent->>'integration_base',v_action.intent->>'candidate_commit')) THEN
            RAISE EXCEPTION 'Unconfirmed changed Main' USING ERRCODE='22023';
        END IF;
        v_done:=v_observed_status='merged' OR (v_observed_status='main_changed' AND NOT v_observation.legacy_writer AND v_action.status<>'completed' AND EXISTS
             (SELECT FROM forge_agent.delivery_project_main_heads h
               WHERE (h.owner_id,h.project_alias,h.commit_sha)=(v_action.owner_id,v_action.project_alias,v_receipt->>'observed_main')));
        IF v_done AND v_action.status='completed' THEN
            -- Preserve the original accepted receipt when reconstructing its absent M28 link.
            IF v_action.result->>'status' IS DISTINCT FROM 'merged' OR
                (v_action.result#>>'{receipt,merge_commit}',v_action.result#>>'{receipt,candidate_tree}',v_action.result#>>'{receipt,expected_main}')
                IS DISTINCT FROM (v_receipt->>'merge_commit',v_receipt->>'candidate_tree',v_receipt->>'expected_main') THEN
                RAISE EXCEPTION 'Conflicting accepted merge evidence' USING ERRCODE='P0009';
            END IF;
            v_outcome:=v_action.result;
        ELSIF v_done THEN
            UPDATE forge_external_workflow.actions SET status=CASE WHEN v_observed_status='merged' THEN 'completed' ELSE 'failed' END,
                result=v_outcome,lease_token=NULL,lease_role=NULL,lease_until=NULL,updated_at=clock_timestamp(),
                checkpoint_digest=NULL,checkpoint_token=NULL,checkpoint_role=NULL,checkpoint_generation=NULL WHERE action_id=p_id;
        ELSIF v_observed_status='main_changed' AND v_observation.legacy_writer THEN
            v_outcome:=jsonb_build_object('status','pending','receipt',v_receipt,'summary','The previous writer lacked an upstream compare fence. Its submission requires independent settlement.');
        ELSIF v_observed_status='main_changed' THEN
            v_outcome:=jsonb_build_object('status','pending','receipt',v_receipt,'summary','Waiting for the protected observer to register the current upstream head.');
        END IF;
        IF v_done AND v_observed_status='merged' THEN
            SELECT * INTO STRICT v_workflow FROM forge_external_workflow.workflows WHERE workflow_id=v_action.workflow_id;
            SELECT correlation_id INTO STRICT v_root_correlation FROM forge_agent.coding_tasks WHERE
                    (owner_id,project_alias,id)=(v_action.owner_id,v_action.project_alias,v_workflow.root_task_id);
            INSERT INTO forge_agent.post_merge_verifications(owner_id,project_alias,source_kind,workflow_id,source_action_id,
                root_task_id,merge_commit,merge_tree,merge_receipt,correlation_id)
              VALUES(v_action.owner_id,v_action.project_alias,'external',v_action.workflow_id,v_action.action_id,v_workflow.root_task_id,v_receipt->>'merge_commit',v_receipt->>'candidate_tree',v_outcome,v_root_correlation)
              ON CONFLICT(owner_id,project_alias,source_kind,workflow_id,merge_commit) DO NOTHING;
            IF NOT EXISTS (SELECT FROM forge_agent.post_merge_verifications v WHERE
                 (v.owner_id,v.project_alias,v.source_kind,v.workflow_id,v.source_action_id,v.merge_commit,v.merge_tree,v.root_task_id,v.correlation_id,v.merge_receipt)=
                 (v_action.owner_id,v_action.project_alias,'external',v_action.workflow_id,v_action.action_id,v_receipt->>'merge_commit',v_receipt->>'candidate_tree',v_workflow.root_task_id,v_root_correlation,v_outcome)) THEN
                RAISE EXCEPTION 'Conflicting post-merge verification' USING ERRCODE='P0009';
            END IF;
        END IF;
        IF v_done THEN PERFORM pg_notify('forge_coding_jobs',''); END IF;
    END IF;
    UPDATE forge_agent.expired_merge_observations SET settled=v_done,receipt=p_result,result=v_outcome,
       predecessor_result=coalesce(predecessor_result,v_action.result),predecessor_digest=coalesce(predecessor_digest,v_action.checkpoint_digest),
       predecessor_generation=coalesce(predecessor_generation,v_action.checkpoint_generation),
       lease_until=NULL,next_poll=clock_timestamp()+interval '15 seconds' WHERE action_id=p_id;
    RETURN v_outcome;
END;
$fn$;

REVOKE ALL ON FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb) TO forge_coding_reconciler;
