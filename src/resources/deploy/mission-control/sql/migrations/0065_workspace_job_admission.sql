-- A proxy can submit or observe only its lease-bound order. Neither a workspace
-- writer nor a proxy is allowed to supply its own verified completion.
CREATE TABLE forge_agent.workspace_job_orders (
    lease uuid PRIMARY KEY,
    owner_id text NOT NULL,
    project_alias text NOT NULL,
    agent text NOT NULL,
    intent jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    job_uid uuid,
    pod_uid uuid,
    result jsonb,
    FOREIGN KEY (owner_id,project_alias,agent) REFERENCES forge_agent.workspace_sync,
    CHECK (result IS NULL OR (job_uid IS NOT NULL AND pod_uid IS NOT NULL AND jsonb_typeof(result)='object'))
);
REVOKE ALL ON forge_agent.workspace_job_orders FROM PUBLIC;

-- The trusted coordinator already uses the peer-authenticated Forge ledger
-- identity. The agent and every checkout Job have no access to this socket.
CREATE FUNCTION forge_agent.admit_workspace_job(p_owner text,p_project text,p_agent text,p_holder uuid,p_lease uuid,p_kind text,p_main text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $body$
DECLARE w forge_agent.workspace_sync%ROWTYPE; o forge_agent.workspace_job_orders%ROWTYPE;
        writer jsonb; request jsonb;
BEGIN
    IF current_setting('forge.coding_owner',true) IS DISTINCT FROM p_owner OR
       session_user<>'forge_agent' THEN
        RAISE EXCEPTION 'workspace job scope denied' USING ERRCODE='42501';
    END IF;
    SELECT * INTO STRICT w FROM forge_agent.workspace_sync
        WHERE (owner_id,project_alias,agent)=(p_owner,p_project,p_agent) FOR UPDATE;
    writer := w.state->'writer'->p_kind;
    IF p_kind NOT IN ('Sync','Repair') OR writer->>'holder' IS DISTINCT FROM p_holder::text
       OR writer->>'lease' IS DISTINCT FROM p_lease::text OR writer#>>'{target,revision}' IS DISTINCT FROM p_main
       OR p_main IS NULL OR p_holder IS NULL OR p_lease IS NULL OR writer IS NULL THEN
        RAISE EXCEPTION 'workspace job no longer owns this lease' USING ERRCODE='42501';
    END IF;
    request := jsonb_build_object('kind',p_kind,'assignment',jsonb_build_object('scope',jsonb_build_object('owner',p_owner,'project',p_project,'agent',p_agent),
        'namespace',w.namespace,'claim',w.claim,'branch','feature/' || p_agent),'main',p_main,
        'lease',p_lease,'repair',CASE WHEN p_kind='Repair' THEN w.state->'repair' ELSE NULL END);
    INSERT INTO forge_agent.workspace_job_orders(lease,owner_id,project_alias,agent,intent)
        VALUES(p_lease,p_owner,p_project,p_agent,request) ON CONFLICT (lease) DO NOTHING;
    SELECT * INTO STRICT o FROM forge_agent.workspace_job_orders WHERE lease=p_lease;
    IF (o.owner_id,o.project_alias,o.agent,o.intent) IS DISTINCT FROM (p_owner,p_project,p_agent,request) THEN
        RAISE EXCEPTION 'workspace job lease already identifies another intent';
    END IF;
    RETURN jsonb_build_object('intent',o.intent,'job_uid',o.job_uid,'pod_uid',o.pod_uid,'result',o.result);
END;
$body$;
REVOKE ALL ON FUNCTION forge_agent.admit_workspace_job(text,text,text,uuid,uuid,text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_agent.admit_workspace_job(text,text,text,uuid,uuid,text,text) TO forge_agent;
