SET LOCAL ROLE forge_agent_owner;

-- The worker may read only active orders in a scope it is enrolled to claim.
-- Retain the order lock until reservation commits, in the same order as writer_grant.
CREATE FUNCTION forge_kernel.active_workspace_claim_orders(p_owner text, p_project text)
RETURNS TABLE (order_lease uuid, intent jsonb)
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
    SELECT o.lease, o.intent
      FROM forge_agent.workspace_job_orders o
      JOIN forge_agent.workspace_sync w USING (owner_id, project_alias, agent)
     WHERE o.owner_id = p_owner AND o.project_alias = p_project
       AND o.stopped_observation IS NULL AND o.result IS NULL
       AND w.state->'writer'->(o.intent->>'kind')->>'lease' = o.lease::text
       AND p_owner = current_setting('forge.coding_owner', true)
       AND EXISTS (
           SELECT 1 FROM forge_agent.coding_worker_grants g
            WHERE g.worker_role = session_user AND g.owner_id = p_owner
              AND g.project_alias = p_project
       )
     ORDER BY o.lease
     LIMIT 2
     FOR UPDATE OF o
$fn$;
REVOKE ALL ON FUNCTION forge_kernel.active_workspace_claim_orders(text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_kernel.active_workspace_claim_orders(text,text) TO forge_coding_worker;

RESET ROLE;

CREATE OR REPLACE FUNCTION forge_workspace_supervisor_api.writer_grant_with_claim(
    p_lease uuid, p_job uuid, p_pod uuid
) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE
    grant_body jsonb;
    binding forge_kernel.work_claim_workspace_bindings%ROWTYPE;
    live_claim boolean;
BEGIN
    grant_body := forge_workspace_supervisor_api.writer_grant(p_lease,p_job,p_pod);
    SELECT b.* INTO binding
      FROM forge_kernel.work_claim_workspace_bindings b
      JOIN forge_agent.workspace_job_orders o
        ON (o.lease,o.owner_id,o.project_alias) = (b.workspace_order_lease,b.owner_id,b.project_alias)
     WHERE o.lease = p_lease AND b.superseded_at IS NULL;

    IF FOUND THEN
        IF binding.writer_job_uid IS NOT NULL AND binding.writer_job_uid <> p_job THEN
            RAISE EXCEPTION 'conflicting writer Job UID for workspace claim %', binding.claim_id
                USING ERRCODE = '23505';
        END IF;
        IF grant_body IS NOT NULL AND binding.writer_job_uid IS NULL THEN
            SELECT wi.work_state = 'in_progress'
                   AND wi.lease_token = binding.claim_id
                   AND wi.lease_expires_at > clock_timestamp()
              INTO live_claim
              FROM forge_kernel.work_items wi
             WHERE wi.work_item_id = binding.work_item_id
             FOR UPDATE;
            IF live_claim IS NOT TRUE THEN
                RAISE EXCEPTION 'inactive workspace claim %', binding.claim_id
                    USING ERRCODE = '55000';
            END IF;
            UPDATE forge_kernel.work_claim_workspace_bindings
               SET writer_job_uid = p_job
             WHERE claim_id = binding.claim_id AND writer_job_uid IS NULL AND superseded_at IS NULL;
            IF NOT FOUND THEN
                RAISE EXCEPTION 'workspace claim changed while granting writer %', binding.claim_id
                    USING ERRCODE = '40001';
            END IF;
        END IF;
    ELSIF EXISTS (
        SELECT 1
          FROM forge_agent.workspace_job_orders o
          JOIN forge_agent.coding_attempts a USING (owner_id, project_alias)
         WHERE o.lease = p_lease
           AND a.reservation_active
           AND a.lease_expires_at > clock_timestamp()
           AND (a.deadline_at IS NULL OR a.deadline_at > clock_timestamp())
    ) THEN
        RAISE EXCEPTION 'active coding claim requires a reservation for workspace order %', p_lease
            USING ERRCODE = '55000';
    END IF;

    RETURN grant_body;
END;
$fn$;
