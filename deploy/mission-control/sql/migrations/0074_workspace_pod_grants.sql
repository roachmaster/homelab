-- The Kubernetes controller can bind the exact Job/Pod once per durable writer.
-- The proxy, writer and other worker roles cannot issue or replace the grant.
CREATE SCHEMA forge_workspace_supervisor_api;
REVOKE ALL ON SCHEMA forge_workspace_supervisor_api FROM PUBLIC;
GRANT USAGE ON SCHEMA forge_workspace_supervisor_api TO forge_workspace_supervisor;
GRANT USAGE ON SCHEMA forge_schema_api TO forge_workspace_supervisor;
GRANT EXECUTE ON FUNCTION forge_schema_api.admit(integer,integer) TO forge_workspace_supervisor;
ALTER TABLE forge_agent.workspace_job_orders ADD COLUMN generation bigint GENERATED ALWAYS AS IDENTITY UNIQUE;
ALTER TABLE forge_agent.workspace_job_orders ADD COLUMN stopped_observation jsonb;
CREATE UNIQUE INDEX workspace_order_bound_job ON forge_agent.workspace_job_orders(job_uid) WHERE job_uid IS NOT NULL;
CREATE UNIQUE INDEX workspace_order_bound_pod ON forge_agent.workspace_job_orders(pod_uid) WHERE pod_uid IS NOT NULL;

CREATE FUNCTION forge_workspace_supervisor_api.pending()
RETURNS TABLE(lease uuid,intent jsonb,job_uid uuid,pod_uid uuid,generation bigint)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
    SELECT o.lease,o.intent,o.job_uid,o.pod_uid,o.generation
    FROM forge_agent.workspace_job_orders o JOIN forge_agent.workspace_sync w USING(owner_id,project_alias,agent)
    WHERE o.owner_id='mission-control' AND o.project_alias='homelab' AND w.namespace='cicd'
      AND o.agent IN ('codex','agy','grok','muse') AND w.claim='forge-' || o.agent || '-proxy-smoke-workspace'
      AND w.state->'writer'->(o.intent->>'kind')->>'lease'=o.lease::text
      AND o.result IS NULL AND o.stopped_observation IS NULL
    ORDER BY o.created_at,o.lease LIMIT 4
$sql$;

CREATE FUNCTION forge_workspace_supervisor_api.bind_pod(p_lease uuid,p_job uuid,p_pod uuid)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE o forge_agent.workspace_job_orders%ROWTYPE; w forge_agent.workspace_sync%ROWTYPE;
BEGIN
    IF p_lease IS NULL OR p_job IS NULL OR p_pod IS NULL OR p_job=p_pod
       OR '00000000-0000-0000-0000-000000000000'::uuid IN(p_lease,p_job,p_pod) THEN
        RAISE EXCEPTION 'invalid workspace grant identities' USING ERRCODE='22023';
    END IF;
    SELECT ws.* INTO w FROM forge_agent.workspace_sync ws JOIN forge_agent.workspace_job_orders j
     USING(owner_id,project_alias,agent) WHERE j.lease=p_lease FOR UPDATE OF ws;
    IF NOT FOUND OR w.owner_id<>'mission-control' OR w.project_alias<>'homelab' OR w.namespace<>'cicd'
       OR w.agent NOT IN ('codex','agy','grok','muse') OR w.claim<>'forge-' || w.agent || '-proxy-smoke-workspace' THEN RETURN NULL; END IF;
    SELECT * INTO STRICT o FROM forge_agent.workspace_job_orders WHERE lease=p_lease FOR UPDATE;
    IF o.result IS NOT NULL OR o.stopped_observation IS NOT NULL OR w.state->'writer'->(o.intent->>'kind')->>'lease' IS DISTINCT FROM p_lease::text
       OR o.job_uid IS NOT NULL AND o.job_uid<>p_job OR o.pod_uid IS NOT NULL AND o.pod_uid<>p_pod THEN RETURN NULL; END IF;
    UPDATE forge_agent.workspace_job_orders SET job_uid=p_job,pod_uid=p_pod WHERE lease=p_lease;
    RETURN o.intent || jsonb_build_object('job_uid',p_job,'pod_uid',p_pod,'generation',o.generation);
END; $sql$;
-- Only non-publication outcomes can settle here. A prepared checkout stays fenced.
CREATE FUNCTION forge_workspace_supervisor_api.record_stop(p_lease uuid,p_job uuid,p_pod uuid,p_evidence jsonb)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE w forge_agent.workspace_sync%ROWTYPE; o forge_agent.workspace_job_orders%ROWTYPE;
    disposition text:=p_evidence#>>'{outcome,status}';
    specimen jsonb:=p_evidence->'pod'; pair record; item jsonb; exits jsonb; names text[]; exit_state jsonb; writer_message text;
BEGIN
    IF disposition IS NULL OR disposition NOT IN ('prepared','aborted','conflict','remote_changed','retry')
       OR jsonb_typeof(p_evidence) IS DISTINCT FROM 'object' OR octet_length(p_evidence::text)>4194304
       OR p_evidence#>>'{pod,metadata,namespace}' IS DISTINCT FROM 'cicd'
       OR p_evidence#>>'{pod,metadata,uid}' IS DISTINCT FROM p_pod::text
       OR (p_evidence#>>'{pod,status,phase}' IN ('Succeeded','Failed')) IS NOT TRUE
       OR (p_evidence#>'{pod,metadata,ownerReferences}' @> jsonb_build_array(jsonb_build_object(
          'apiVersion','batch/v1','kind','Job','uid',p_job,'controller',true))) IS NOT TRUE THEN
        RETURN false;
    END IF;
    IF specimen->>'apiVersion' IS DISTINCT FROM 'v1' OR specimen->>'kind' IS DISTINCT FROM 'Pod' OR
       specimen#>>'{status,reason}' IN ('NodeLost','NodeShutdown','ContainerStatusUnknown') OR
       (disposition IN ('prepared','aborted') AND specimen#>>'{status,phase}'<>'Succeeded') OR
       (SELECT count(*) FROM jsonb_array_elements(specimen#>'{metadata,ownerReferences}') r WHERE r->'controller'='true'::jsonb)<>1 THEN RETURN false; END IF;
    FOR pair IN SELECT * FROM (VALUES ('containers','containerStatuses'),('initContainers','initContainerStatuses'),
        ('ephemeralContainers','ephemeralContainerStatuses')) p(declared,observed) LOOP
        names:=ARRAY[]::text[];
        FOR item IN SELECT value FROM jsonb_array_elements(COALESCE(specimen->'spec'->pair.declared,'[]')) LOOP
            IF NULLIF(item->>'name','') IS NULL OR item->>'name'=ANY(names) THEN RETURN false; END IF;
            names:=array_append(names,item->>'name');
        END LOOP;
        IF pair.declared='containers' AND NOT ('writer'=ANY(names)) THEN RETURN false; END IF;
        exits:=COALESCE(specimen->'status'->pair.observed,'[]');
        FOR item IN SELECT value FROM jsonb_array_elements(exits) LOOP
            exit_state:=item#>'{state,terminated}';
            IF ((item->>'name')=ANY(names)) IS NOT TRUE
               OR exit_state IS NULL OR item->'state' IS DISTINCT FROM jsonb_build_object('terminated',exit_state)
               OR (exit_state->>'finishedAt' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T.+Z$') IS NOT TRUE
               OR exit_state->>'finishedAt' LIKE '0001-%' OR exit_state->>'reason' IN ('NodeLost','ContainerStatusUnknown')
               OR (jsonb_typeof(exit_state->'exitCode')='number' AND (exit_state->>'exitCode')::numeric BETWEEN 0 AND 255) IS NOT TRUE THEN RETURN false; END IF;
            names:=array_remove(names,item->>'name');
            IF pair.declared='containers' AND item->>'name'='writer' THEN
                IF exit_state->'exitCode'<>'0'::jsonb THEN RETURN false; END IF;
                writer_message:=exit_state->>'message';
            END IF;
        END LOOP;
        IF cardinality(names)<>0 THEN RETURN false; END IF;
    END LOOP;
    IF writer_message IS NULL OR octet_length(writer_message)>4096 THEN RETURN false; END IF;
    BEGIN
        IF p_evidence ? 'attachment' THEN
            IF disposition<>'conflict' OR jsonb_typeof(p_evidence->'attachment')<>'string'
               OR octet_length(p_evidence->>'attachment') NOT BETWEEN 4097 AND 983040
               OR (p_evidence->>'attachment')::jsonb IS DISTINCT FROM p_evidence->'outcome'
               OR writer_message::jsonb IS DISTINCT FROM jsonb_build_object('conflict_bytes',octet_length(p_evidence->>'attachment'),
                   'sha256',encode(sha256(convert_to(p_evidence->>'attachment','UTF8')),'hex')) THEN RETURN false; END IF;
        ELSIF writer_message::jsonb IS DISTINCT FROM p_evidence->'outcome' THEN RETURN false; END IF;
    EXCEPTION WHEN invalid_text_representation THEN RETURN false; END;
    SELECT ws.* INTO w FROM forge_agent.workspace_sync ws JOIN forge_agent.workspace_job_orders j
      USING(owner_id,project_alias,agent) WHERE j.lease=p_lease FOR UPDATE OF ws;
    IF NOT FOUND OR w.owner_id<>'mission-control' OR w.project_alias<>'homelab' OR w.namespace<>'cicd'
       OR w.agent NOT IN ('codex','agy','grok','muse') OR w.claim<>'forge-' || w.agent || '-proxy-smoke-workspace' THEN RETURN false; END IF;
    SELECT * INTO STRICT o FROM forge_agent.workspace_job_orders WHERE lease=p_lease FOR UPDATE;
    IF p_job IS NULL OR p_pod IS NULL OR o.job_uid IS DISTINCT FROM p_job OR o.pod_uid IS DISTINCT FROM p_pod
       OR w.state->'writer'->(o.intent->>'kind')->>'lease' IS DISTINCT FROM p_lease::text THEN RETURN false; END IF;
    IF o.stopped_observation IS NOT NULL THEN RETURN o.stopped_observation=p_evidence; END IF;
    IF o.result IS NOT NULL THEN RETURN false; END IF;
    UPDATE forge_agent.workspace_job_orders SET stopped_observation=p_evidence,
       result=CASE WHEN disposition='prepared' THEN NULL ELSE p_evidence END
       WHERE lease=p_lease;
    RETURN true;
END; $sql$;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA forge_workspace_supervisor_api FROM PUBLIC;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA forge_workspace_supervisor_api TO forge_workspace_supervisor;
