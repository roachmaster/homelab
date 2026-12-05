-- The original writer can describe source bytes. Only the bound supervisor can
-- queue those bytes as verification input after confirming the writer stopped.
CREATE TABLE forge_agent.workspace_verification_inputs (
    lease uuid PRIMARY KEY REFERENCES forge_agent.workspace_job_orders,
    verification_id uuid UNIQUE NOT NULL DEFAULT gen_random_uuid(),
    generation bigint NOT NULL CHECK (generation > 0),
    job_uid uuid NOT NULL,
    pod_uid uuid NOT NULL,
    input_state text NOT NULL CHECK (input_state IN ('bundle_ready','capture_required','invalid_historical_evidence')),
    checkout jsonb NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
REVOKE ALL ON forge_agent.workspace_verification_inputs FROM PUBLIC;
DO $acl$ BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_agent.workspace_verification_inputs FROM muse_events;
    END IF;
END; $acl$;


-- Validate the Rust receipt without accepting numeric JSON as a Git identity.
CREATE FUNCTION forge_agent.workspace_input_state(intent jsonb,lease uuid,c jsonb)
RETURNS text LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE b jsonb:=c->'bundle'; repair jsonb:=intent->'repair'; original text;
BEGIN
    IF intent->>'kind'='Sync' AND repair='null'::jsonb THEN original:=lease::text;
    ELSIF intent->>'kind'='Repair' AND repair#>>'{conflict,main_revision}'=intent->>'main'
        AND (coalesce(repair->'stage','"first"'::jsonb)='"first"'::jsonb OR repair->'stage' ? 'retry')
        THEN original:=repair->>'task_id';
    ELSE RETURN NULL; END IF;
    IF original IS NULL OR jsonb_typeof(c) IS DISTINCT FROM 'object' THEN RETURN NULL; END IF;
    IF c-ARRAY['attempt','assigned_branch','fetched_feature','checkpoint','candidate','candidate_tree','bundle'] <> '{}'::jsonb OR
        c->'attempt' IS DISTINCT FROM jsonb_build_object('scope',intent#>'{assignment,scope}','lease',original,'main_revision',intent->>'main') OR
        c->'assigned_branch' IS DISTINCT FROM intent#>'{assignment,branch}' OR
        EXISTS (SELECT FROM unnest(ARRAY['checkpoint','candidate','candidate_tree','fetched_feature']) k
                WHERE jsonb_typeof(c->k) IS DISTINCT FROM 'string' OR ((c->>k) ~ '^[0-9a-f]{40}$') IS NOT TRUE) THEN
        RETURN NULL;
    END IF;
    IF NOT c ? 'bundle' THEN RETURN 'capture_required'; END IF;
    IF jsonb_typeof(b) IS DISTINCT FROM 'object' THEN RETURN NULL; END IF;
    IF b-ARRAY['bytes','sha256'] <> '{}'::jsonb OR
        jsonb_typeof(b->'bytes') IS DISTINCT FROM 'number' OR ((b->>'bytes') ~ '^[1-9][0-9]{0,8}$') IS NOT TRUE OR
        jsonb_typeof(b->'sha256') IS DISTINCT FROM 'string' OR ((b->>'sha256') ~ '^[0-9a-f]{64}$') IS NOT TRUE THEN RETURN NULL; END IF;
    IF (b->>'bytes')::bigint>134217728 THEN RETURN NULL; END IF;
    RETURN 'bundle_ready';
END; $sql$;
REVOKE ALL ON FUNCTION forge_agent.workspace_input_state(jsonb,uuid,jsonb) FROM PUBLIC;

-- M74 remains available during a rolling upgrade. Attach the durable input to
-- its first positively observed stop, including calls from an older supervisor.
CREATE FUNCTION forge_agent.queue_stopped_workspace_input()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE c jsonb:=NEW.stopped_observation#>'{outcome,checkout}'; disposition text;
BEGIN
    disposition:=forge_agent.workspace_input_state(NEW.intent,NEW.lease,c);
    IF disposition IS NULL THEN RAISE EXCEPTION 'invalid prepared workspace checkout'; END IF;
    INSERT INTO forge_agent.workspace_verification_inputs(lease,generation,job_uid,pod_uid,input_state,checkout)
        VALUES(NEW.lease,NEW.generation,NEW.job_uid,NEW.pod_uid,disposition,c);
    RETURN NEW;
END; $sql$;
REVOKE ALL ON FUNCTION forge_agent.queue_stopped_workspace_input() FROM PUBLIC;
CREATE TRIGGER queue_stopped_workspace_input AFTER UPDATE OF stopped_observation ON forge_agent.workspace_job_orders
    FOR EACH ROW WHEN (OLD.stopped_observation IS NULL AND NEW.stopped_observation#>>'{outcome,status}'='prepared')
    EXECUTE FUNCTION forge_agent.queue_stopped_workspace_input();

-- Preserve every already-stopped input; a legacy writer with no transfer
-- descriptor requires a fresh capture and retains its original stop and lease.
INSERT INTO forge_agent.workspace_verification_inputs(lease,generation,job_uid,pod_uid,input_state,checkout)
SELECT o.lease,o.generation,o.job_uid,o.pod_uid,coalesce(forge_agent.workspace_input_state(o.intent,o.lease,
    o.stopped_observation#>'{outcome,checkout}'),'invalid_historical_evidence'),
    coalesce(o.stopped_observation#>'{outcome,checkout}','null'::jsonb)
FROM forge_agent.workspace_job_orders o WHERE o.stopped_observation#>>'{outcome,status}'='prepared';

CREATE FUNCTION forge_workspace_supervisor_api.record_prepared(p_lease uuid,p_job uuid,p_pod uuid,p_evidence jsonb)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE o forge_agent.workspace_job_orders%ROWTYPE;
BEGIN
    IF p_evidence#>>'{outcome,status}' IS DISTINCT FROM 'prepared' THEN RETURN false; END IF;
    SELECT * INTO o FROM forge_agent.workspace_job_orders WHERE lease=p_lease;
    IF NOT FOUND OR o.job_uid IS DISTINCT FROM p_job OR o.pod_uid IS DISTINCT FROM p_pod OR
       forge_agent.workspace_input_state(o.intent,p_lease,p_evidence#>'{outcome,checkout}') IS DISTINCT FROM 'bundle_ready' THEN RETURN false; END IF;
    RETURN forge_workspace_supervisor_api.record_stop(p_lease,p_job,p_pod,p_evidence);
END; $sql$;
REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.record_prepared(uuid,uuid,uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.record_prepared(uuid,uuid,uuid,jsonb) TO forge_workspace_supervisor;
