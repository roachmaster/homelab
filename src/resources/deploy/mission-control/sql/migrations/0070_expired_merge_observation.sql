-- Execution deadlines expire write authority. A separate leased observer may
-- read the protected upstream and settle evidence after the last write lease.
CREATE TABLE forge_agent.expired_merge_observations (
    action_id uuid PRIMARY KEY REFERENCES forge_external_workflow.actions,
    observation_generation integer NOT NULL DEFAULT 0,
    original_generation integer NOT NULL,
    legacy_writer boolean NOT NULL,
    observer name NOT NULL,
    token uuid NOT NULL,
    lease_until timestamptz,
    next_poll timestamptz NOT NULL DEFAULT clock_timestamp(),
    settled boolean NOT NULL DEFAULT false,
    predecessor_result jsonb,
    predecessor_digest text,
    predecessor_generation integer,
    receipt jsonb,
    result jsonb,
    UNIQUE(token)
);
REVOKE ALL ON forge_agent.expired_merge_observations FROM PUBLIC;
DO $reader$ BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_agent.expired_merge_observations FROM muse_events;
    END IF;
END; $reader$;

CREATE FUNCTION forge_agent.expired_merge_due(a forge_external_workflow.actions)
RETURNS boolean LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $fn$
    SELECT (a).kind='merge' AND (a).generation>0 AND (((a).deadline_at<=statement_timestamp() OR (a).generation>=10000)
       AND ((a).status='queued' OR ((a).status='leased' AND (a).lease_until<=statement_timestamp())
         OR ((a).status='failed' AND (a).result->>'summary'='The bounded trusted delivery retry deadline was exhausted.'
             ))
       OR ((a).status='completed' AND (a).result->>'status'='merged'
            AND NOT EXISTS (SELECT FROM forge_agent.post_merge_verifications v WHERE v.source_kind='external' AND v.source_action_id=(a).action_id)
            AND ((a).deadline_at<=statement_timestamp() OR EXISTS (SELECT FROM forge_external_workflow.workflows w
                 WHERE w.workflow_id=(a).workflow_id AND (NOT w.enabled OR w.phase IN ('cancelled','completed','escalated'))))))
       AND NOT EXISTS (SELECT FROM forge_agent.expired_merge_observations o WHERE o.action_id=(a).action_id AND o.settled)
$fn$;
REVOKE ALL ON FUNCTION forge_agent.expired_merge_due(forge_external_workflow.actions) FROM PUBLIC;

CREATE FUNCTION forge_coding_reconciler_api.external_delivery_claim_v3(p_owner text,p_worker text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE a forge_external_workflow.actions%ROWTYPE; o forge_agent.expired_merge_observations%ROWTYPE;
BEGIN
    IF p_worker IS NULL OR p_worker!~'^[A-Za-z0-9_.-]{1,64}$' OR p_owner IS NULL THEN
        RAISE EXCEPTION 'Invalid delivery observation worker' USING ERRCODE='22023';
    END IF;
    SELECT x.* INTO a FROM forge_external_workflow.actions x
     JOIN forge_external_workflow.workflows w USING(workflow_id)
     JOIN forge_external_workflow.delivery_grants g ON (g.owner_id,g.project_alias,g.worker_role)=(x.owner_id,x.project_alias,session_user)
     LEFT JOIN forge_agent.expired_merge_observations h ON h.action_id=x.action_id
     WHERE x.owner_id=p_owner AND x.kind='merge' AND g.enabled AND forge_agent.expired_merge_due(x)
       AND (h.action_id IS NULL OR (h.next_poll<=clock_timestamp() AND (h.lease_until IS NULL OR h.lease_until<=clock_timestamp())))
       AND EXISTS (SELECT FROM forge_external_agent.scope_grants s
                    WHERE (s.owner_id,s.project_alias,s.profile_alias)=(w.owner_id,w.project_alias,w.author_profile) AND s.enabled)
     ORDER BY x.deadline_at,x.action_id FOR UPDATE OF x SKIP LOCKED LIMIT 1;
    IF NOT FOUND THEN RETURN forge_coding_reconciler_api.external_delivery_claim_v2(p_owner,p_worker); END IF;
    INSERT INTO forge_agent.expired_merge_observations(action_id,original_generation,legacy_writer,observation_generation,observer,token,lease_until)
        VALUES(a.action_id,a.generation,a.updated_at < (SELECT applied_at FROM forge_agent.schema_migrations WHERE version=69),1,session_user,gen_random_uuid(),clock_timestamp()+interval '90 seconds')
        ON CONFLICT(action_id) DO UPDATE SET token=excluded.token,observer=excluded.observer,lease_until=excluded.lease_until,
            observation_generation=forge_agent.expired_merge_observations.observation_generation+1,receipt=NULL,result=NULL
        WHERE NOT forge_agent.expired_merge_observations.settled
          AND forge_agent.expired_merge_observations.original_generation=a.generation
          AND (forge_agent.expired_merge_observations.lease_until IS NULL OR forge_agent.expired_merge_observations.lease_until<=clock_timestamp())
          AND forge_agent.expired_merge_observations.next_poll<=clock_timestamp()
        RETURNING * INTO o;
    IF NOT FOUND THEN RETURN NULL; END IF;
    RETURN jsonb_build_object('action_id',a.action_id,'workflow_id',a.workflow_id,'project_alias',a.project_alias,
       'kind','expired_merge_observation','generation',o.observation_generation,'token',o.token,
       'lease_until',to_char(o.lease_until AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
       'request',a.intent || jsonb_build_object('observation_only',true,'previous_receipt','{}'::jsonb));
END;
$fn$;

CREATE FUNCTION forge_coding_reconciler_api.external_observation_renew(p_id uuid,p_gen integer,p_token uuid)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
BEGIN
    UPDATE forge_agent.expired_merge_observations o SET lease_until=clock_timestamp()+interval '90 seconds'
      FROM forge_external_workflow.actions a,forge_external_workflow.workflows w,forge_external_workflow.delivery_grants g
     WHERE o.action_id=p_id AND a.action_id=p_id AND w.workflow_id=a.workflow_id AND a.generation=o.original_generation
       AND (o.observation_generation,o.token,o.observer)=(p_gen,p_token,session_user)
       AND o.lease_until>clock_timestamp() AND NOT o.settled AND forge_agent.expired_merge_due(a)
       AND (g.owner_id,g.project_alias,g.worker_role)=(a.owner_id,a.project_alias,session_user) AND g.enabled
       AND EXISTS (SELECT FROM forge_external_agent.scope_grants s WHERE
            (s.owner_id,s.project_alias,s.profile_alias)=(w.owner_id,w.project_alias,w.author_profile) AND s.enabled);
    IF NOT FOUND THEN RAISE EXCEPTION 'Stale merge observation' USING ERRCODE='P0009'; END IF;
    RETURN true;
END;
$fn$;

CREATE FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(p_id uuid,p_gen integer,p_token uuid,p_result jsonb)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE a forge_external_workflow.actions%ROWTYPE; w forge_external_workflow.workflows%ROWTYPE;
        o forge_agent.expired_merge_observations%ROWTYPE; r jsonb:=p_result->'receipt'; observed_status text:=p_result->>'status';
        outcome jsonb:=p_result; done boolean:=false; root_correlation uuid;
BEGIN
    IF jsonb_typeof(p_result) IS DISTINCT FROM 'object' OR octet_length(p_result::text)>65536
       OR jsonb_typeof(r) IS DISTINCT FROM 'object' OR observed_status IS NULL THEN
        RAISE EXCEPTION 'Invalid merge observation' USING ERRCODE='22023';
    END IF;
    SELECT * INTO STRICT a FROM forge_external_workflow.actions WHERE action_id=p_id;
    PERFORM pg_advisory_xact_lock(hashtextextended(a.owner_id||E'\n'||a.project_alias,2026111901));
    SELECT * INTO STRICT a FROM forge_external_workflow.actions WHERE action_id=p_id FOR UPDATE;
    SELECT * INTO o FROM forge_agent.expired_merge_observations WHERE action_id=p_id FOR UPDATE;
    IF NOT FOUND OR (o.observation_generation,o.token,o.observer) IS DISTINCT FROM (p_gen,p_token,session_user) THEN
        RAISE EXCEPTION 'Stale merge observation' USING ERRCODE='P0009';
    END IF;
    IF NOT EXISTS (SELECT FROM forge_external_workflow.delivery_grants g JOIN forge_external_workflow.workflows w
              ON (g.owner_id,g.project_alias)=(w.owner_id,w.project_alias) WHERE w.workflow_id=a.workflow_id
              AND g.worker_role=session_user AND g.enabled AND EXISTS (SELECT FROM forge_external_agent.scope_grants s
                WHERE (s.owner_id,s.project_alias,s.profile_alias)=(w.owner_id,w.project_alias,w.author_profile) AND s.enabled)) THEN
        RAISE EXCEPTION 'Merge observation scope revoked' USING ERRCODE='42501';
    END IF;
    IF o.receipt IS NOT NULL THEN
        IF o.receipt IS DISTINCT FROM p_result THEN RAISE EXCEPTION 'Conflicting merge observation replay' USING ERRCODE='P0009'; END IF;
        RETURN o.result;
    END IF;
    PERFORM forge_coding_reconciler_api.external_observation_renew(p_id,p_gen,p_token);
    IF observed_status IN ('merged','main_changed') OR (observed_status='pending' AND r ? 'observed_unchanged_main') THEN
        IF (r->>'workflow_id',r->>'candidate_commit',r->>'candidate_tree',r->>'expected_main',r->>'merge_commit')
             IS DISTINCT FROM (a.workflow_id::text,a.intent->>'candidate_commit',a.intent->>'candidate_tree',a.intent->>'integration_base',a.intent->>'candidate_commit')
           OR a.intent->>'candidate_commit' IS NULL OR a.intent->>'candidate_tree' IS NULL OR a.intent->>'integration_base' IS NULL
           OR a.intent#>>'{verification,result}' IS DISTINCT FROM 'SUCCESS'
           OR a.intent#>'{verification,cleanup_confirmed}' IS DISTINCT FROM 'true'::jsonb
           OR a.intent#>>'{verification,candidate_commit}' IS DISTINCT FROM a.intent->>'candidate_commit'
           OR a.intent#>>'{verification,candidate_tree}' IS DISTINCT FROM a.intent->>'candidate_tree'
           OR jsonb_typeof(a.intent->'gate_manifest_sha256') IS DISTINCT FROM 'string'
           OR btrim(a.intent->>'gate_manifest_sha256')=''
           OR a.intent#>>'{verification,gate_manifest_sha256}' IS DISTINCT FROM a.intent->>'gate_manifest_sha256' THEN
            RAISE EXCEPTION 'Expired merge observation identity mismatch' USING ERRCODE='22023';
        END IF;
        IF observed_status='pending' THEN
            IF r->>'observed_unchanged_main' IS DISTINCT FROM a.intent->>'integration_base'
               OR r->'observation_generation' IS DISTINCT FROM to_jsonb(p_gen) THEN
                RAISE EXCEPTION 'Unconfirmed merge base' USING ERRCODE='22023';
            END IF;
            -- A delayed original update can still succeed against this unchanged OID.
            -- Preserve the project reservation and the original evidence for re-observation.
            outcome:=jsonb_build_object('status','pending','receipt',r,'summary','Execution expired; the original upstream write remains unconfirmed.');
        ELSIF observed_status='main_changed' AND (r->>'observed_main' IS NULL OR r->>'observed_main' !~ '^[0-9a-f]{40}$'
              OR r->>'observed_main' IN (a.intent->>'integration_base',a.intent->>'candidate_commit')) THEN
            RAISE EXCEPTION 'Unconfirmed changed Main' USING ERRCODE='22023';
        END IF;
        done:=observed_status='merged' OR (observed_status='main_changed' AND NOT o.legacy_writer AND a.status<>'completed' AND EXISTS
             (SELECT FROM forge_agent.delivery_project_main_heads h
               WHERE (h.owner_id,h.project_alias,h.commit_sha)=(a.owner_id,a.project_alias,r->>'observed_main')));
        IF done AND a.status='completed' THEN
            -- Preserve the original accepted receipt when reconstructing its absent M28 link.
            IF a.result->>'status' IS DISTINCT FROM 'merged' OR
                (a.result#>>'{receipt,merge_commit}',a.result#>>'{receipt,candidate_tree}',a.result#>>'{receipt,expected_main}')
                IS DISTINCT FROM (r->>'merge_commit',r->>'candidate_tree',r->>'expected_main') THEN
                RAISE EXCEPTION 'Conflicting accepted merge evidence' USING ERRCODE='P0009';
            END IF;
            outcome:=a.result;
        ELSIF done THEN
            UPDATE forge_external_workflow.actions SET status=CASE WHEN observed_status='merged' THEN 'completed' ELSE 'failed' END,
                result=outcome,lease_token=NULL,lease_role=NULL,lease_until=NULL,updated_at=clock_timestamp(),
                checkpoint_digest=NULL,checkpoint_token=NULL,checkpoint_role=NULL,checkpoint_generation=NULL WHERE action_id=p_id;
        ELSIF observed_status='main_changed' AND o.legacy_writer THEN
            outcome:=jsonb_build_object('status','pending','receipt',r,'summary','The previous writer lacked an upstream compare fence. Its submission requires independent settlement.');
        ELSIF observed_status='main_changed' THEN
            outcome:=jsonb_build_object('status','pending','receipt',r,'summary','Waiting for the protected observer to register the current upstream head.');
        END IF;
        IF done AND observed_status='merged' THEN
            SELECT * INTO STRICT w FROM forge_external_workflow.workflows WHERE workflow_id=a.workflow_id;
            SELECT correlation_id INTO STRICT root_correlation FROM forge_agent.coding_tasks WHERE
                    (owner_id,project_alias,id)=(a.owner_id,a.project_alias,w.root_task_id);
            INSERT INTO forge_agent.post_merge_verifications(owner_id,project_alias,source_kind,workflow_id,source_action_id,
                root_task_id,merge_commit,merge_tree,merge_receipt,correlation_id)
              VALUES(a.owner_id,a.project_alias,'external',a.workflow_id,a.action_id,w.root_task_id,r->>'merge_commit',r->>'candidate_tree',outcome,root_correlation)
              ON CONFLICT(owner_id,project_alias,source_kind,workflow_id,merge_commit) DO NOTHING;
            IF NOT EXISTS (SELECT FROM forge_agent.post_merge_verifications v WHERE
                 (v.owner_id,v.project_alias,v.source_kind,v.workflow_id,v.source_action_id,v.merge_commit,v.merge_tree,v.root_task_id,v.correlation_id,v.merge_receipt)=
                 (a.owner_id,a.project_alias,'external',a.workflow_id,a.action_id,r->>'merge_commit',r->>'candidate_tree',w.root_task_id,root_correlation,outcome)) THEN
                RAISE EXCEPTION 'Conflicting post-merge verification' USING ERRCODE='P0009';
            END IF;
        END IF;
        IF done THEN PERFORM pg_notify('forge_coding_jobs',''); END IF;
    END IF;
    UPDATE forge_agent.expired_merge_observations SET settled=done,receipt=p_result,result=outcome,
       predecessor_result=coalesce(predecessor_result,a.result),predecessor_digest=coalesce(predecessor_digest,a.checkpoint_digest),
       predecessor_generation=coalesce(predecessor_generation,a.checkpoint_generation),
       lease_until=NULL,next_poll=clock_timestamp()+interval '15 seconds' WHERE action_id=p_id;
    RETURN outcome;
END;
$fn$;
REVOKE ALL ON FUNCTION forge_coding_reconciler_api.external_delivery_claim_v3(text,text),
    forge_coding_reconciler_api.external_observation_renew(uuid,integer,uuid),
    forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.external_delivery_claim_v3(text,text),
    forge_coding_reconciler_api.external_observation_renew(uuid,integer,uuid),
    forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb) TO forge_coding_reconciler;

-- Older coordinators may have applied their generic deadline timeout while the
-- remote outcome was unknown. Keep those post-upgrade actions fenced too.
DO $gate$
DECLARE f regprocedure:='forge_agent.main_merge_admissible(text,text,text,uuid,uuid,boolean)'::regprocedure; prior text; updated text; original text;
BEGIN
    SELECT prosrc,pg_get_functiondef(oid) INTO STRICT prior,original FROM pg_proc WHERE oid=f;
    IF encode(sha256(convert_to(prior,'UTF8')),'hex')<>'e237a6b29fc8a0bb8e4bcff1021cda8c92a0f94aaab4fb55211e878255a46721' THEN
        RAISE EXCEPTION 'Unexpected predecessor merge admission';
    END IF;
    updated:=replace(prior,$old$AND (a.status='leased' OR (a.status='queued' AND a.generation>0$old$,$new$AND (a.status='leased' OR forge_agent.expired_merge_due(a) OR (a.status='queued' AND a.generation>0$new$);
    updated:=replace(updated,$old$a.status='pending' AND a.intent IS NOT NULL AND NOT forge_agent.native_merge_base_confirmed(a)$old$,$new$a.status='pending' AND a.intent IS NOT NULL$new$);
    updated:=replace(updated,$old$a.status='queued' AND a.generation>0 AND NOT forge_agent.external_merge_base_confirmed(a)$old$,$new$a.status='queued' AND a.generation>0$new$);
    IF encode(sha256(convert_to(updated,'UTF8')),'hex')<>'ad3bc07b2cf0f4a501fa76b5fef4d16d125d10922f6ec1559e90e314c3f74cfd' THEN
        RAISE EXCEPTION 'Unexpected expired merge admission';
    END IF;
    EXECUTE replace(original,prior,updated);
END; $gate$;

-- The existing periodic reconciler verifies open PRs and checks the reservation epoch.
-- Permit that worker to retire an escalated branch only after definitive observation.
DO $branch$
DECLARE f regprocedure:='forge_coding_reconciler_api.agent_branch_reconcilable_reservations(integer)'::regprocedure;
        prior text; original text; updated text;
BEGIN
    SELECT prosrc,pg_get_functiondef(oid) INTO STRICT prior,original FROM pg_proc WHERE oid=f;
    IF encode(sha256(convert_to(prior,'UTF8')),'hex')<>'b582670013a94f889615306f8e0aac992f45268ee12d2762b6cdbf8f943cd75d' THEN
        RAISE EXCEPTION 'Unexpected predecessor branch reconciliation';
    END IF;
    updated:=prior;
    updated:=replace(updated,$old$AND ew.phase IN ('completed', 'cancelled')$old$,$new$AND (ew.phase IN ('completed', 'cancelled') OR (ew.phase='escalated' AND EXISTS (SELECT FROM forge_external_workflow.actions ea
                          JOIN forge_agent.expired_merge_observations o USING(action_id)
                          WHERE (ea.owner_id,ea.project_alias,ea.workflow_id)=(ew.owner_id,ew.project_alias,ew.workflow_id)
                            AND ea.kind='merge' AND ea.generation=o.original_generation AND o.settled
                            AND ((ea.status='completed' AND o.result->>'status'='merged')
                              OR (ea.status='failed' AND o.result->>'status'='main_changed')))))$new$);
    updated:=replace(updated,$old$AND ea.status IN ('pending', 'leased')$old$,$new$AND (ea.status IN ('queued','leased') OR forge_agent.expired_merge_due(ea))$new$);
    updated:=replace(updated,$old$CASE WHEN ew.phase = 'completed' THEN 'merged' ELSE 'cancelled' END$old$,$new$CASE WHEN ew.phase='completed' THEN 'merged'
                               WHEN ew.phase='escalated' THEN 'failed_terminal' ELSE 'cancelled' END$new$);
    IF encode(sha256(convert_to(updated,'UTF8')),'hex')<>'c387981bbc1e7b1d9283896b48420194c959a1c23063c37eb27b8d54b6618ba1' THEN
        RAISE EXCEPTION 'Unexpected terminal branch reconciliation';
    END IF;
    EXECUTE replace(original,prior,updated);
END; $branch$;
