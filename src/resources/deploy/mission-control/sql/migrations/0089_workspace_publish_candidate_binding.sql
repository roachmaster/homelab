-- Migration 0089: Bind verified workspace publish receipts to the stopped
-- checkout's candidate_commit and candidate_tree in PostgreSQL.
--
-- Additive migration only: migrations 0001..0088 and the 6-argument M0088
-- forge_agent.record_verified_publish_receipt overload remain untouched.

CREATE FUNCTION forge_agent.record_verified_publish_receipt(
    p_owner text,
    p_project text,
    p_agent text,
    p_source_lease uuid,
    p_verification_digest text,
    p_verified_by text,
    p_candidate_commit text,
    p_candidate_tree text
)
RETURNS uuid
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $body$
DECLARE
    v_input      forge_agent.workspace_verification_inputs%ROWTYPE;
    v_order      forge_agent.workspace_job_orders%ROWTYPE;
    v_receipt    forge_kernel.workspace_publish_receipts%ROWTYPE;
    v_target_ref text;
BEGIN
    IF session_user NOT IN ('forge_agent', 'forge_coding_reconciler', 'forge_agent_owner')
       OR (session_user = 'forge_agent'
           AND pg_catalog.current_setting('forge.coding_owner', true) IS DISTINCT FROM p_owner) THEN
        RAISE EXCEPTION 'verified publish receipt scope denied' USING ERRCODE = '42501';
    END IF;

    IF p_owner IS NULL OR pg_catalog.btrim(p_owner) = ''
       OR p_project IS NULL OR (p_project ~ '^[A-Za-z0-9_.-]{1,64}$') IS NOT TRUE
       OR p_agent NOT IN ('codex', 'grok', 'agy', 'muse')
       OR p_source_lease IS NULL
       OR p_source_lease = '00000000-0000-0000-0000-000000000000'::uuid
       OR p_verification_digest IS NULL
       OR (p_verification_digest ~ '^[0-9a-f]{64}$') IS NOT TRUE
       OR p_verification_digest = pg_catalog.repeat('0', 64)
       OR p_verified_by IS NULL OR pg_catalog.btrim(p_verified_by) = ''
       OR pg_catalog.octet_length(p_verified_by) > 128
       OR p_candidate_commit IS NULL
       OR (p_candidate_commit ~ '^[0-9a-f]{40}$') IS NOT TRUE
       OR p_candidate_tree IS NULL
       OR (p_candidate_tree ~ '^[0-9a-f]{40}$') IS NOT TRUE THEN
        RAISE EXCEPTION 'invalid verified publish receipt arguments' USING ERRCODE = '22023';
    END IF;

    SELECT i.* INTO v_input
      FROM forge_agent.workspace_verification_inputs i
      JOIN forge_agent.workspace_job_orders o USING (lease)
     WHERE i.lease = p_source_lease
       AND o.owner_id = p_owner
       AND o.project_alias = p_project
       AND o.agent = p_agent;
    IF NOT FOUND OR v_input.input_state <> 'bundle_ready' THEN
        RAISE EXCEPTION 'missing bundle-ready workspace verification input' USING ERRCODE = '42501';
    END IF;

    SELECT * INTO STRICT v_order
      FROM forge_agent.workspace_job_orders
     WHERE lease = p_source_lease;

    IF forge_agent.workspace_input_state(v_order.intent, v_order.lease, v_input.checkout)
       IS DISTINCT FROM 'bundle_ready' THEN
        RAISE EXCEPTION 'workspace verification input failed receipt validation' USING ERRCODE = '42501';
    END IF;

    IF (v_input.checkout->>'candidate' = p_candidate_commit
        AND v_input.checkout->>'candidate_tree' = p_candidate_tree) IS NOT TRUE THEN
        RAISE EXCEPTION 'verified publish receipt candidate mismatch' USING ERRCODE = '42501';
    END IF;

    v_target_ref := 'refs/heads/feature/' || p_agent;

    INSERT INTO forge_kernel.workspace_publish_receipts (
        owner_id,
        project_alias,
        agent,
        source_lease,
        verification_digest,
        target_ref,
        checkout,
        verified_by
    ) VALUES (
        p_owner,
        p_project,
        p_agent,
        p_source_lease,
        p_verification_digest,
        v_target_ref,
        v_input.checkout,
        p_verified_by
    )
    ON CONFLICT (source_lease) DO NOTHING;

    SELECT * INTO STRICT v_receipt
      FROM forge_kernel.workspace_publish_receipts
     WHERE source_lease = p_source_lease;

    IF (v_receipt.owner_id, v_receipt.project_alias, v_receipt.agent,
        v_receipt.verification_digest, v_receipt.target_ref, v_receipt.checkout)
       IS DISTINCT FROM
       (p_owner, p_project, p_agent,
        p_verification_digest, v_target_ref, v_input.checkout) THEN
        RAISE EXCEPTION 'verified publish receipt already exists with different digest or checkout'
            USING ERRCODE = '23505';
    END IF;

    RETURN v_receipt.receipt_id;
END;
$body$;

REVOKE ALL ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text, text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text, text, text)
    TO forge_agent, forge_coding_reconciler;
