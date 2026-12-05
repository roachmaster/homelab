-- Only the immediate next writer of the same assigned claim may recover an
-- index lock. An intervening feature lease consumes the opportunity too.
CREATE TABLE forge_workspace_supervisor_api.index_recovery (
    owner_id text NOT NULL, project_alias text NOT NULL, agent text NOT NULL,
    assignment jsonb NOT NULL, previous jsonb NOT NULL, successor uuid,
    PRIMARY KEY(owner_id,project_alias,agent)
);
REVOKE ALL ON forge_workspace_supervisor_api.index_recovery FROM PUBLIC,forge_workspace_supervisor;

CREATE FUNCTION forge_workspace_supervisor_api.remember_oom() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
BEGIN
    IF OLD.stopped_observation IS NULL AND NEW.stopped_observation#>>'{outcome,status}'='oom_killed' THEN
        INSERT INTO forge_workspace_supervisor_api.index_recovery(owner_id,project_alias,agent,assignment,previous,successor)
        VALUES(NEW.owner_id,NEW.project_alias,NEW.agent,NEW.intent->'assignment',
               jsonb_build_object('lease',NEW.lease,'pod_uid',NEW.pod_uid,'job_uid',NEW.job_uid,'generation',NEW.generation),NULL)
        ON CONFLICT(owner_id,project_alias,agent) DO UPDATE SET assignment=excluded.assignment,previous=excluded.previous,successor=NULL;
    END IF;
    RETURN NEW;
END; $sql$;
CREATE TRIGGER remember_exact_oom AFTER UPDATE OF stopped_observation ON forge_agent.workspace_job_orders
    FOR EACH ROW EXECUTE FUNCTION forge_workspace_supervisor_api.remember_oom();

CREATE FUNCTION forge_workspace_supervisor_api.bind_next_writer() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE writer jsonb:=NEW.state->'writer'; successor_lease uuid;
BEGIN
    IF jsonb_typeof(writer) IS DISTINCT FROM 'object' OR writer IS NOT DISTINCT FROM OLD.state->'writer' THEN RETURN NEW; END IF;
    SELECT (value->>'lease')::uuid INTO STRICT successor_lease FROM jsonb_each(writer);
    IF successor_lease IS NULL THEN RAISE EXCEPTION 'workspace writer has no lease'; END IF;
    DELETE FROM forge_workspace_supervisor_api.index_recovery r WHERE
        (r.owner_id,r.project_alias,r.agent)=(NEW.owner_id,NEW.project_alias,NEW.agent) AND
        r.successor IS NOT NULL AND r.successor<>successor_lease;
    UPDATE forge_workspace_supervisor_api.index_recovery r SET successor=successor_lease WHERE
        (r.owner_id,r.project_alias,r.agent)=(NEW.owner_id,NEW.project_alias,NEW.agent) AND
        r.successor IS NULL AND r.previous->>'lease'<>successor_lease::text;
    RETURN NEW;
END; $sql$;
CREATE TRIGGER bind_workspace_lock_successor AFTER UPDATE OF state ON forge_agent.workspace_sync
    FOR EACH ROW EXECUTE FUNCTION forge_workspace_supervisor_api.bind_next_writer();

CREATE FUNCTION forge_workspace_supervisor_api.writer_grant(p_lease uuid,p_job uuid,p_pod uuid)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE grant_body jsonb; prior jsonb; a jsonb;
BEGIN
    grant_body:=forge_workspace_supervisor_api.bind_pod(p_lease,p_job,p_pod);
    IF grant_body IS NULL THEN RETURN NULL; END IF;
    a:=grant_body->'assignment';
    SELECT r.previous INTO prior FROM forge_workspace_supervisor_api.index_recovery r WHERE
        (r.owner_id,r.project_alias,r.agent)=(a#>>'{scope,owner}',a#>>'{scope,project}',a#>>'{scope,agent}')
        AND r.assignment=a AND r.successor=p_lease;
    IF prior IS NOT NULL THEN RETURN grant_body || jsonb_build_object('stopped_predecessor',prior); END IF;
    RETURN grant_body;
END; $sql$;
REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.remember_oom(),forge_workspace_supervisor_api.bind_next_writer(),
    forge_workspace_supervisor_api.writer_grant(uuid,uuid,uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.writer_grant(uuid,uuid,uuid) TO forge_workspace_supervisor;
