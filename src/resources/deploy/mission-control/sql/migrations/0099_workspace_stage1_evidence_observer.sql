-- Migration 0099: Read-only active-claim Stage-1 evidence observer lookup (`forge_kernel`, additive).
--
-- Design authority: Q14a-01 (Gemini Option B PULL ruling, 2026-12-15).
-- `forge-workspace-control` connects as `forge_agent`, which holds SELECT on the
-- 0092 `forge_kernel.stage1_evidence_attestations` ledger and 0094/0097/0098
-- claim bindings, but holds zero direct SELECT on `forge_agent.workspace_verification_inputs`
-- (0080, owner-only) or `forge_agent.workspace_job_orders` (0065).
--
-- Mirrors migration 0098's SECURITY DEFINER lookup shape: exposes a single
-- read-only STABLE lookup function scoped strictly to `forge_agent` and the
-- transaction's bound internal owner scope (`forge.coding_owner`, `forge.kernel_owner`,
-- `forge.kernel_boundary = 'internal'`). Zero raw table grants are added.
--
-- Additive migration only: migrations 0001..0098 remain byte-immutable.

SET LOCAL ROLE forge_agent_owner;

CREATE FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(
    p_owner         text,
    p_project       text,
    p_agent         text,
    p_source_lease  uuid,
    p_main_revision text
)
RETURNS TABLE (
    claim_id                uuid,
    work_item_id            uuid,
    correlation_id          uuid,
    candidate_commit        text,
    candidate_tree_sha      text,
    policy_digest           text,
    policy_version          text,
    evidence_rule           text,
    suite                   text,
    execution_profile       text,
    locator                 text,
    sub_event_id            uuid,
    artifact_sha256         text,
    authenticated_principal text,
    authenticated_db_role   text,
    artifact_body           bytea
)
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    IF session_user <> 'forge_agent'
       OR pg_catalog.current_setting('forge.coding_owner', true) IS DISTINCT FROM p_owner
       OR pg_catalog.current_setting('forge.kernel_owner', true) IS DISTINCT FROM p_owner
       OR pg_catalog.current_setting('forge.kernel_boundary', true) IS DISTINCT FROM 'internal' THEN
        RAISE EXCEPTION 'active workspace Stage-1 evidence observation scope denied'
            USING ERRCODE = '42501';
    END IF;

    IF p_owner IS NULL
       OR pg_catalog.btrim(p_owner) = ''
       OR pg_catalog.octet_length(p_owner) > 128
       OR p_project IS NULL
       OR (p_project ~ '^[A-Za-z0-9_.-]{1,64}$') IS NOT TRUE
       OR p_agent IS NULL
       OR p_agent NOT IN ('codex', 'grok', 'agy', 'muse')
       OR p_source_lease IS NULL
       OR p_source_lease = '00000000-0000-0000-0000-000000000000'::uuid
       OR p_main_revision IS NULL
       OR (p_main_revision ~ '^[0-9a-f]{40}$') IS NOT TRUE THEN
        RAISE EXCEPTION 'invalid active workspace Stage-1 evidence lookup arguments'
            USING ERRCODE = '22023';
    END IF;

    RETURN QUERY
    SELECT b.claim_id,
           wi.work_item_id,
           o_k.correlation_id,
           i.checkout ->> 'candidate'            AS candidate_commit,
           i.checkout ->> 'candidate_tree'       AS candidate_tree_sha,
           spb.policy_digest                     AS policy_digest,
           att.policy_version                    AS policy_version,
           att.evidence_rule                     AS evidence_rule,
           att.suite                             AS suite,
           att.execution_profile                 AS execution_profile,
           att.locator                           AS locator,
           att.sub_event_id                      AS sub_event_id,
           att.artifact_sha256                   AS artifact_sha256,
           att.authenticated_principal           AS authenticated_principal,
           att.authenticated_db_role             AS authenticated_db_role,
           a.body                                AS artifact_body
      FROM forge_agent.workspace_job_orders o
      JOIN forge_agent.workspace_sync w
        ON w.owner_id = o.owner_id
       AND w.project_alias = o.project_alias
       AND w.agent = o.agent
      JOIN forge_agent.workspace_verification_inputs i
        ON i.lease = o.lease
      JOIN forge_kernel.work_claim_workspace_bindings b
        ON b.workspace_order_lease = o.lease
       AND b.owner_id = o.owner_id
       AND b.project_alias = o.project_alias
       AND b.visibility_boundary = 'internal'
      JOIN forge_kernel.work_items wi
        ON wi.work_item_id = b.work_item_id
       AND wi.owner_id = b.owner_id
       AND wi.project_alias = b.project_alias
       AND wi.visibility_boundary = 'internal'
      JOIN forge_kernel.orchestrations o_k
        ON o_k.correlation_id = wi.correlation_id
       AND o_k.owner_id = wi.owner_id
       AND o_k.project_alias = wi.project_alias
       AND o_k.visibility_boundary = 'internal'
      JOIN forge_kernel.orchestration_stage_policy_bindings spb
        ON spb.correlation_id = o_k.correlation_id
       AND spb.root_policy_digest = o_k.policy_digest
       AND spb.policy_scope = 'stage1_feature_merge'
      JOIN forge_kernel.frozen_policies fp
        ON fp.policy_digest = spb.policy_digest
       AND fp.policy_kind = spb.policy_scope
      JOIN forge_kernel.stage1_evidence_attestations att
        ON att.owner_id = o_k.owner_id
       AND att.project_alias = o_k.project_alias
       AND att.visibility_boundary = 'internal'
       AND att.correlation_id = o_k.correlation_id
       AND att.policy_digest = spb.policy_digest
       AND att.candidate_tree_sha = (i.checkout ->> 'candidate_tree')
      JOIN forge_kernel.sub_events se
        ON se.sub_event_id = att.sub_event_id
       AND se.correlation_id = att.correlation_id
       AND se.seq = att.seq
       AND se.node_kind = 'stage1.evidence'
       AND se.actor_id = att.authenticated_principal
       AND se.artifact_sha256 = att.artifact_sha256
      JOIN forge_kernel.principal_session_bindings psb
        ON psb.db_role = att.authenticated_db_role
       AND psb.principal_id = att.authenticated_principal
       AND psb.owner_id = att.owner_id
       AND psb.visibility_boundary = 'internal'
       AND psb.active = true
      JOIN forge_kernel.principals p
        ON p.principal_id = att.authenticated_principal
       AND p.owner_id = att.owner_id
       AND p.active = true
      JOIN forge_kernel.capability_grants g
        ON g.principal_id = p.principal_id
       AND g.owner_id = att.owner_id
       AND g.project_alias = att.project_alias
       AND g.capability = 'ci.verify.execute'
       AND g.revoked_at IS NULL
       AND (g.expires_at IS NULL OR g.expires_at > pg_catalog.clock_timestamp())
      JOIN forge_kernel.artifacts a
        ON a.sha256 = att.artifact_sha256
     WHERE o.lease = p_source_lease
       AND o.owner_id = p_owner
       AND o.project_alias = p_project
       AND o.agent = p_agent
       AND o.intent ->> 'kind' IN ('Sync', 'Repair')
       AND o.result IS NULL
       AND o.stopped_observation IS NOT NULL
       AND o.stopped_observation #>> '{outcome,status}' = 'prepared'
       AND w.state -> 'writer' -> (o.intent ->> 'kind') ->> 'lease' = o.lease::text
       AND i.input_state = 'bundle_ready'
       AND i.job_uid = o.job_uid
       AND i.pod_uid = o.pod_uid
       AND forge_agent.workspace_input_state(o.intent, o.lease, i.checkout) = 'bundle_ready'
       AND i.checkout #>> '{attempt,main_revision}' = p_main_revision
       AND b.superseded_at IS NULL
       AND b.writer_job_uid IS NOT NULL
       AND b.writer_job_uid = i.job_uid
       AND b.claimed_by IN ('forge_coding_worker', 'forge_coding_worker:' || p_agent)
       AND wi.work_state = 'in_progress'
       AND wi.terminal_outcome IS NULL
       AND wi.settled_at IS NULL
       AND wi.owner_agent = p_agent
       AND wi.lease_token = b.claim_id
       AND wi.lease_expires_at > pg_catalog.clock_timestamp()
       AND (wi.policy_digest IS NULL OR wi.policy_digest = o_k.policy_digest)
       AND (wi.candidate_commit_oid IS NULL OR wi.candidate_commit_oid = (i.checkout ->> 'candidate'))
       AND (wi.candidate_tree_sha IS NULL OR wi.candidate_tree_sha = (i.checkout ->> 'candidate_tree'))
       AND o_k.status NOT IN ('succeeded', 'failed', 'cancelled', 'escalated')
       AND att.evidence_rule IN ('unit_test_run', 'component_test_report')
       AND fp.spec ->> 'policy_version' = att.policy_version
       AND fp.spec -> att.evidence_rule ->> 'verifier' = att.authenticated_principal
       AND fp.spec -> att.evidence_rule ->> 'suite' = att.suite
       AND fp.spec -> att.evidence_rule ->> 'execution_profile' = att.execution_profile
       AND pg_catalog.encode(pg_catalog.sha256(a.body), 'hex') = att.artifact_sha256
     ORDER BY att.evidence_rule ASC, att.seq ASC;
END;
$fn$;

ALTER FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(text, text, text, uuid, text)
    OWNER TO forge_agent_owner;

REVOKE ALL ON FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(text, text, text, uuid, text)
    FROM PUBLIC;

DO $acl$
DECLARE
    reader_role text;
BEGIN
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = reader_role) THEN
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(text, text, text, uuid, text) FROM %I',
                reader_role
            );
        END IF;
    END LOOP;
END;
$acl$;

GRANT EXECUTE ON FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(text, text, text, uuid, text)
    TO forge_agent;

RESET ROLE;
