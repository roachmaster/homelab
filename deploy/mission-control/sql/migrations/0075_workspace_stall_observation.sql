-- An unreachable writer never releases its checkout by elapsing a deadline.
-- A durable diagnostic survives missed notifications. The same Job remains eligible for re-observation.
CREATE TABLE forge_workspace_supervisor_api.workspace_observation_gaps (
    lease uuid PRIMARY KEY REFERENCES forge_agent.workspace_job_orders(lease),
    unknown_since timestamptz NOT NULL
);
CREATE TABLE forge_workspace_supervisor_api.workspace_stall_dead_letters (
    lease uuid PRIMARY KEY REFERENCES forge_agent.workspace_job_orders(lease),
    owner_id text NOT NULL, project_alias text NOT NULL, agent text NOT NULL,
    job_uid uuid NOT NULL, pod_uid uuid NOT NULL, unknown_since timestamptz NOT NULL,
    alerted_at timestamptz NOT NULL, recovered_at timestamptz
);
REVOKE ALL ON forge_workspace_supervisor_api.workspace_observation_gaps,
    forge_workspace_supervisor_api.workspace_stall_dead_letters FROM PUBLIC;

CREATE FUNCTION forge_workspace_supervisor_api.probe(p_lease uuid,p_job uuid,p_pod uuid,p_unknown boolean)
RETURNS text LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE w forge_agent.workspace_sync%ROWTYPE; o forge_agent.workspace_job_orders%ROWTYPE;
    first_unknown timestamptz; observed timestamptz:=clock_timestamp();
BEGIN
    IF p_unknown IS NULL OR p_job IS NULL OR p_pod IS NULL THEN RETURN 'fenced'; END IF;
    -- The same lock order as bind_pod and record_stop. A delayed observer cannot record a new owner's stall.
    SELECT ws.* INTO w FROM forge_agent.workspace_sync ws JOIN forge_agent.workspace_job_orders j
      USING(owner_id,project_alias,agent) WHERE j.lease=p_lease FOR UPDATE OF ws;
    IF NOT FOUND OR w.owner_id<>'mission-control' OR w.project_alias<>'homelab' OR w.namespace<>'cicd'
       OR w.agent NOT IN ('codex','agy','grok','muse') OR w.claim<>'forge-' || w.agent || '-proxy-smoke-workspace' THEN RETURN 'fenced'; END IF;
    SELECT * INTO STRICT o FROM forge_agent.workspace_job_orders WHERE lease=p_lease FOR UPDATE;
    IF o.job_uid IS DISTINCT FROM p_job OR o.pod_uid IS DISTINCT FROM p_pod OR
       w.state->'writer'->(o.intent->>'kind')->>'lease' IS DISTINCT FROM p_lease::text THEN RETURN 'fenced'; END IF;
    IF NOT p_unknown OR o.stopped_observation IS NOT NULL THEN
        DELETE FROM forge_workspace_supervisor_api.workspace_observation_gaps WHERE lease=p_lease;
        UPDATE forge_workspace_supervisor_api.workspace_stall_dead_letters SET recovered_at=observed
          WHERE lease=p_lease AND recovered_at IS NULL;
        RETURN 'observed';
    END IF;
    INSERT INTO forge_workspace_supervisor_api.workspace_observation_gaps VALUES(p_lease,observed) ON CONFLICT DO NOTHING;
    SELECT unknown_since INTO STRICT first_unknown FROM forge_workspace_supervisor_api.workspace_observation_gaps WHERE lease=p_lease;
    IF observed-first_unknown<interval '5 minutes' THEN RETURN 'tracking'; END IF;
    INSERT INTO forge_workspace_supervisor_api.workspace_stall_dead_letters
       (lease,owner_id,project_alias,agent,job_uid,pod_uid,unknown_since,alerted_at)
       VALUES (p_lease,w.owner_id,w.project_alias,w.agent,p_job,p_pod,first_unknown,observed) ON CONFLICT DO NOTHING;
    IF FOUND THEN
        PERFORM pg_notify('forge_workspace_stall',p_lease::text);
        RETURN 'new_alert';
    END IF;
    RETURN 'already_alerted';
END; $sql$;

CREATE FUNCTION forge_workspace_supervisor_api.close_observation_gap()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
BEGIN
    DELETE FROM forge_workspace_supervisor_api.workspace_observation_gaps WHERE lease=NEW.lease;
    UPDATE forge_workspace_supervisor_api.workspace_stall_dead_letters SET recovered_at=clock_timestamp()
      WHERE lease=NEW.lease AND recovered_at IS NULL;
    RETURN NEW;
END; $sql$;
CREATE TRIGGER close_workspace_observation_gap AFTER UPDATE OF stopped_observation ON forge_agent.workspace_job_orders
    FOR EACH ROW WHEN (NEW.stopped_observation IS NOT NULL AND OLD.stopped_observation IS NULL)
    EXECUTE FUNCTION forge_workspace_supervisor_api.close_observation_gap();
REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.probe(uuid,uuid,uuid,boolean),
    forge_workspace_supervisor_api.close_observation_gap() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.probe(uuid,uuid,uuid,boolean) TO forge_workspace_supervisor;
