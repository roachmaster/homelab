-- Keep the original claim and writer identities after settlement or supersession.
SET LOCAL ROLE forge_agent_owner;

ALTER TABLE forge_kernel.work_claim_workspace_bindings
    ALTER COLUMN writer_job_uid DROP NOT NULL,
    DROP CONSTRAINT work_claim_workspace_bindings_order_lease_uidx,
    ADD COLUMN superseded_at timestamptz,
    ADD CHECK (superseded_at IS NULL OR writer_job_uid IS NULL);

CREATE UNIQUE INDEX work_claim_workspace_bindings_active_order_uidx
    ON forge_kernel.work_claim_workspace_bindings (workspace_order_lease)
    WHERE superseded_at IS NULL;

DROP TRIGGER work_claim_workspace_bindings_immutable_guard
    ON forge_kernel.work_claim_workspace_bindings;
CREATE TRIGGER work_claim_workspace_bindings_immutable_guard
    BEFORE DELETE OR TRUNCATE ON forge_kernel.work_claim_workspace_bindings
    FOR EACH STATEMENT
    EXECUTE FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation();

CREATE FUNCTION forge_kernel._guard_workspace_claim_update()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $fn$
BEGIN
    IF OLD.writer_job_uid IS NULL AND OLD.superseded_at IS NULL
       AND ((NEW.writer_job_uid IS NULL) <> (NEW.superseded_at IS NULL))
       AND (NEW.superseded_at IS NULL OR NOT EXISTS (
           SELECT 1 FROM forge_kernel.work_items wi
            WHERE wi.work_item_id = OLD.work_item_id AND wi.lease_token = OLD.claim_id
              AND wi.work_state = 'in_progress' AND wi.lease_expires_at > clock_timestamp()
       ))
       AND (to_jsonb(NEW) - 'writer_job_uid' - 'superseded_at')
           = (to_jsonb(OLD) - 'writer_job_uid' - 'superseded_at')
    THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'workspace claim binding identity or final state is immutable'
        USING ERRCODE = '42501';
END;
$fn$;
REVOKE ALL ON FUNCTION forge_kernel._guard_workspace_claim_update() FROM PUBLIC;

CREATE TRIGGER work_claim_workspace_bindings_update_guard
    BEFORE UPDATE ON forge_kernel.work_claim_workspace_bindings
    FOR EACH ROW EXECUTE FUNCTION forge_kernel._guard_workspace_claim_update();

GRANT UPDATE (superseded_at) ON forge_kernel.work_claim_workspace_bindings
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;

RESET ROLE;

-- Lock the admitted order before locking the queue item. The grant path
-- takes these locks in the same order, so recording the UID cannot outrun
-- an in-flight reservation.
CREATE FUNCTION forge_kernel.lock_workspace_claim_order(
    p_lease uuid, p_owner text, p_project text, p_principal text
) RETURNS text LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE assigned_agent text;
BEGIN
    SELECT o.agent INTO assigned_agent FROM forge_agent.workspace_job_orders o
      JOIN forge_agent.workspace_sync w USING (owner_id, project_alias, agent)
     WHERE o.lease = p_lease
       AND o.owner_id = p_owner AND o.project_alias = p_project
       AND p_owner = current_setting('forge.kernel_owner', true)
       AND p_principal IN ('forge_coding_worker', 'forge_coding_worker:' || o.agent)
       AND w.state->'writer'->(o.intent->>'kind')->>'lease' = p_lease::text
       AND o.job_uid IS NULL AND o.stopped_observation IS NULL AND o.result IS NULL
     FOR UPDATE OF o;
    RETURN assigned_agent;
END;
$fn$;

REVOKE ALL ON FUNCTION forge_kernel.lock_workspace_claim_order(uuid,text,text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_kernel.lock_workspace_claim_order(uuid,text,text,text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;

-- Complete in the same transaction as bind_pod. Preserve the predecessor
-- attachment and all existing workspace admission fences.
CREATE FUNCTION forge_workspace_supervisor_api.writer_grant_with_claim(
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
    END IF;

    RETURN grant_body;
END;
$fn$;

REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.writer_grant_with_claim(uuid,uuid,uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.writer_grant_with_claim(uuid,uuid,uuid)
    TO forge_workspace_supervisor;
