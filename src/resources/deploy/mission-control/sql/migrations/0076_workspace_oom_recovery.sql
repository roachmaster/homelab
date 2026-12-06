-- Only the supervisor can persist a terminal OOM from an already-bound writer.
-- This records an operational failure; no writer success message exists after SIGKILL.
CREATE FUNCTION forge_workspace_supervisor_api.record_oom(p_lease uuid,p_job uuid,p_pod uuid,p_evidence jsonb)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE ws forge_agent.workspace_sync%ROWTYPE; ord forge_agent.workspace_job_orders%ROWTYPE;
    pod jsonb:=p_evidence->'pod'; pair record; declared jsonb; observed jsonb;
    item jsonb; terminated jsonb; names text[];
BEGIN
    IF p_lease IS NULL OR p_job IS NULL OR p_pod IS NULL OR p_job=p_pod OR
       '00000000-0000-0000-0000-000000000000'::uuid IN(p_lease,p_job,p_pod) OR
       jsonb_typeof(p_evidence) IS DISTINCT FROM 'object' OR octet_length(p_evidence::text)>4194304 OR
       p_evidence IS DISTINCT FROM jsonb_build_object('pod',pod,'outcome',jsonb_build_object('status','oom_killed')) OR
       pod->>'kind' IS DISTINCT FROM 'Pod' OR pod->>'apiVersion' IS DISTINCT FROM 'v1' OR
       pod#>>'{metadata,namespace}' IS DISTINCT FROM 'cicd' OR pod#>>'{metadata,uid}' IS DISTINCT FROM p_pod::text OR
       pod#>>'{status,phase}' IS DISTINCT FROM 'Failed' OR pod#>>'{status,reason}' IN ('NodeLost','NodeShutdown','ContainerStatusUnknown') OR
       jsonb_typeof(pod#>'{metadata,ownerReferences}') IS DISTINCT FROM 'array' THEN RETURN false; END IF;
    IF (SELECT count(*) FROM jsonb_array_elements(pod#>'{metadata,ownerReferences}') r WHERE r->'controller'='true'::jsonb)<>1 OR
       NOT (pod#>'{metadata,ownerReferences}' @> jsonb_build_array(jsonb_build_object(
           'apiVersion','batch/v1','kind','Job','uid',p_job,'controller',true))) THEN RETURN false; END IF;
    FOR pair IN SELECT * FROM (VALUES ('containers','containerStatuses'),('initContainers','initContainerStatuses'),
                                      ('ephemeralContainers','ephemeralContainerStatuses')) p(spec,status) LOOP
        declared:=coalesce(pod->'spec'->pair.spec,'[]'); observed:=coalesce(pod->'status'->pair.status,'[]');
        IF jsonb_typeof(declared)<>'array' OR jsonb_typeof(observed)<>'array' THEN RETURN false; END IF;
        names:=ARRAY[]::text[];
        FOR item IN SELECT value FROM jsonb_array_elements(declared) LOOP
            IF nullif(item->>'name','') IS NULL OR item->>'name'=ANY(names) THEN RETURN false; END IF;
            names:=array_append(names,item->>'name');
        END LOOP;
        IF pair.spec='containers' AND NOT ('writer'=ANY(names)) THEN RETURN false; END IF;
        FOR item IN SELECT value FROM jsonb_array_elements(observed) LOOP
            terminated:=item#>'{state,terminated}';
            IF (item->>'name'=ANY(names)) IS NOT TRUE OR jsonb_typeof(terminated) IS DISTINCT FROM 'object' OR
               item->'state' IS DISTINCT FROM jsonb_build_object('terminated',terminated) OR
               (terminated->>'finishedAt' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T.+Z$') IS NOT TRUE OR
               terminated->>'finishedAt' LIKE '0001-%' OR NOT pg_input_is_valid(terminated->>'finishedAt','timestamp with time zone') OR
               terminated->>'reason' IN ('NodeLost','NodeShutdown','ContainerStatusUnknown') OR
               jsonb_typeof(terminated->'exitCode') IS DISTINCT FROM 'number' OR
               (terminated->>'exitCode' ~ '^[0-9]{1,3}$') IS NOT TRUE THEN RETURN false; END IF;
            IF (terminated->>'exitCode')::int>255 THEN RETURN false; END IF;
            IF pair.spec='containers' AND item->>'name'='writer' AND
               (terminated->>'reason' IS DISTINCT FROM 'OOMKilled' OR terminated->'exitCode' IS DISTINCT FROM '137'::jsonb) THEN RETURN false; END IF;
            names:=array_remove(names,item->>'name');
        END LOOP;
        IF cardinality(names)<>0 THEN RETURN false; END IF;
    END LOOP;
    SELECT w.* INTO ws FROM forge_agent.workspace_sync w JOIN forge_agent.workspace_job_orders o
      USING(owner_id,project_alias,agent) WHERE o.lease=p_lease FOR UPDATE OF w;
    IF NOT FOUND OR ws.owner_id<>'mission-control' OR ws.project_alias<>'homelab' OR ws.namespace<>'cicd' OR
       ws.agent NOT IN ('codex','agy','grok','muse') OR ws.claim<>('forge-'||ws.agent||'-proxy-smoke-workspace') THEN RETURN false; END IF;
    SELECT * INTO STRICT ord FROM forge_agent.workspace_job_orders WHERE lease=p_lease FOR UPDATE;
    IF ord.job_uid IS DISTINCT FROM p_job OR ord.pod_uid IS DISTINCT FROM p_pod OR
       ws.state->'writer'->(ord.intent->>'kind')->>'lease' IS DISTINCT FROM p_lease::text THEN RETURN false; END IF;
    IF ord.stopped_observation IS NOT NULL THEN RETURN ord.stopped_observation=p_evidence; END IF;
    IF ord.result IS NOT NULL THEN RETURN false; END IF;
    UPDATE forge_agent.workspace_job_orders SET stopped_observation=p_evidence,result=p_evidence WHERE lease=p_lease;
    RETURN true;
END; $sql$;
REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.record_oom(uuid,uuid,uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.record_oom(uuid,uuid,uuid,jsonb) TO forge_workspace_supervisor;
