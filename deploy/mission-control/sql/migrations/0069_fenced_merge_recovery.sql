-- A recovered claim may observe an uncertain write. Only a later fenced
-- claim may repeat it after an exact observation and normal Main admission.
-- Old binaries use their original RPCs and cannot receive recovery leases.
-- Drain writes issued under the preceding REST contract before switching the
-- upstream protocol. The preflight and the real migration take the same locks.
LOCK TABLE forge_agent.coding_workflow_actions, forge_external_workflow.actions IN ACCESS EXCLUSIVE MODE;
DO $drain$ BEGIN
    IF EXISTS (SELECT FROM forge_agent.coding_workflow_actions WHERE kind='merge'
                AND (status='leased' OR (status='pending' AND intent IS NOT NULL)))
       OR EXISTS (SELECT FROM forge_external_workflow.actions WHERE kind='merge'
                   AND (status='leased' OR (status='queued' AND generation>0))) THEN
        RAISE EXCEPTION 'Unsettled prior-version Main merge lease' USING ERRCODE='55000';
    END IF;
END; $drain$;

CREATE TABLE forge_agent.main_merge_observations (
    action_id uuid NOT NULL REFERENCES forge_agent.coding_workflow_actions(action_id),
    lease_token uuid NOT NULL,
    expected_main text NOT NULL CHECK (expected_main ~ '^[0-9a-f]{40}$'),
    observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(action_id,lease_token)
);
REVOKE ALL ON forge_agent.main_merge_observations FROM PUBLIC;
DO $reader$ BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_agent.main_merge_observations FROM muse_events;
    END IF;
END; $reader$;

CREATE FUNCTION forge_agent.external_merge_base_confirmed(a forge_external_workflow.actions)
RETURNS boolean LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $fn$
    SELECT coalesce((a).kind='merge' AND (a).status='queued' AND (a).checkpoint_generation=(a).generation
        AND (a).result->>'status'='pending'
        AND (a).result->'receipt'->'observation_generation'=to_jsonb((a).generation)
        AND (a).result->'receipt'->>'observed_unchanged_main'=(a).intent->>'integration_base'
        AND (a).result->'receipt'->>'expected_main'=(a).intent->>'integration_base'
        AND (a).result->'receipt'->>'candidate_commit'=(a).intent->>'candidate_commit'
        AND (a).result->'receipt'->>'candidate_tree'=(a).intent->>'candidate_tree'
        AND (a).result->'receipt'->>'workflow_id'=(a).workflow_id::text,false)
$fn$;
REVOKE ALL ON FUNCTION forge_agent.external_merge_base_confirmed(forge_external_workflow.actions) FROM PUBLIC;

CREATE FUNCTION forge_agent.native_merge_base_confirmed(a forge_agent.coding_workflow_actions)
RETURNS boolean LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $fn$
    SELECT (a).status='pending' AND EXISTS (SELECT FROM forge_agent.main_merge_observations p
        WHERE (p.action_id,p.lease_token,p.expected_main)=((a).action_id,(a).lease_token,(a).intent->>'expected_main'))
$fn$;
REVOKE ALL ON FUNCTION forge_agent.native_merge_base_confirmed(forge_agent.coding_workflow_actions) FROM PUBLIC;

CREATE FUNCTION forge_agent.main_merge_admissible(p_owner text,p_project text,p_lane text,p_action uuid,p_workflow uuid,p_can_observe boolean)
RETURNS boolean LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE root_task uuid;
BEGIN
    -- Same project key as delivery_register_post_merge. A fresh VOLATILE query
    -- observes the last claimant's commit after acquiring its transaction lock.
    IF NOT pg_try_advisory_xact_lock(hashtextextended(p_owner||E'\n'||p_project,2026111901)) THEN
        RETURN false;
    END IF;
    IF p_lane='native' THEN
        SELECT root_task_id INTO root_task FROM forge_agent.coding_workflows
         WHERE (owner_id,project_alias,workflow_id)=(p_owner,p_project,p_workflow);
    ELSIF p_lane='external' THEN
        SELECT root_task_id INTO root_task FROM forge_external_workflow.workflows
         WHERE (owner_id,project_alias,workflow_id)=(p_owner,p_project,p_workflow);
    END IF;
    IF root_task IS NULL THEN RETURN false; END IF;

    -- The remote write can outlive a lease. Only its original action may
    -- reconcile it. An accepted external merge still awaits its M28 evidence
    -- until the external coordinator commits the workflow checkpoint.
    IF EXISTS (SELECT FROM forge_agent.coding_workflow_actions a
                WHERE (a.owner_id,a.project_alias)=(p_owner,p_project) AND a.kind='merge'
                  AND (p_lane<>'native' OR a.action_id<>p_action)
                  AND (a.status IN ('leased','needs_reconcile') OR (a.status='pending' AND a.intent IS NOT NULL AND NOT forge_agent.native_merge_base_confirmed(a))))
       OR EXISTS (SELECT FROM forge_external_workflow.actions a
                   WHERE (a.owner_id,a.project_alias)=(p_owner,p_project) AND a.kind='merge'
                     AND (p_lane<>'external' OR a.action_id<>p_action)
                     AND (a.status='leased' OR (a.status='queued' AND a.generation>0 AND NOT forge_agent.external_merge_base_confirmed(a))
                         OR (a.status='completed' AND a.result->>'status'='merged' AND NOT EXISTS
                             (SELECT FROM forge_agent.post_merge_verifications v
                               WHERE (v.owner_id,v.project_alias,v.source_kind,v.source_action_id)=
                                     (p_owner,p_project,'external',a.action_id))))) THEN
        RETURN false;
    END IF;

    -- Re-observe a possible earlier write even when main verification has
    -- started. Both claim responses mark resumed submissions observation-only.
    IF (p_lane='native' AND EXISTS (SELECT FROM forge_agent.coding_workflow_actions
         a WHERE action_id=p_action AND intent IS NOT NULL AND status IN ('pending','leased') AND NOT forge_agent.native_merge_base_confirmed(a)))
       OR (p_lane='external' AND EXISTS (SELECT FROM forge_external_workflow.actions
         a WHERE action_id=p_action AND generation>0 AND status IN ('queued','leased') AND NOT forge_agent.external_merge_base_confirmed(a))) THEN
        RETURN p_can_observe;
    END IF;
    -- The current protected head may come from a confirmed workflow or the
    -- independent main observer. A failure permits only its admitted repair
    -- root. A pass requires its receipt and durable release operation.
    -- An initial observer may create a pending baseline for this very OID.
    -- Acting on an empty set of protected heads would bypass that baseline.
    IF NOT EXISTS (SELECT FROM forge_agent.delivery_project_main_heads
                    WHERE (owner_id,project_alias)=(p_owner,p_project)) THEN RETURN false; END IF;
    RETURN NOT EXISTS (
        WITH current_verifications(id) AS (
            SELECT l.verification_id FROM forge_agent.workspace_main_target t
              JOIN forge_agent.delivery_post_merge_links l ON l.post_merge_id=t.post_merge_id
             WHERE (t.owner_id,t.project_alias)=(p_owner,p_project)
            UNION
            SELECT h.verification_id FROM forge_agent.delivery_project_main_heads h
             WHERE (h.owner_id,h.project_alias)=(p_owner,p_project)
        )
        SELECT FROM current_verifications h JOIN forge_agent.delivery_ledger d ON d.verification_id=h.id
         WHERE d.superseded_by IS NULL AND NOT (
             (d.verification_status='passed' AND d.verification_receipt IS NOT NULL
              AND EXISTS (SELECT FROM forge_agent.main_release_candidates c WHERE c.verification_id=h.id
                          AND c.commit_sha=d.commit_sha AND c.tree_sha=d.tree_sha AND c.passing_receipt=d.verification_receipt))
             OR (d.verification_status='failed' AND EXISTS
                 (SELECT FROM forge_agent.delivery_operations o WHERE o.verification_id=h.id
                   AND o.kind='repair' AND o.status='admitted' AND o.task_id=root_task))
         )
    );
END;
$fn$;
REVOKE ALL ON FUNCTION forge_agent.main_merge_admissible(text,text,text,uuid,uuid,boolean) FROM PUBLIC;

CREATE OR REPLACE FUNCTION forge_agent.main_merge_admissible(p_owner text,p_project text,p_lane text,p_action uuid,p_workflow uuid)
RETURNS boolean LANGUAGE sql VOLATILE SET search_path=pg_catalog,pg_temp AS $fn$
    -- Compatibility claimants can perform their other kinds of work. Main
    -- writers require the versioned claim and upstream compare-and-swap.
    SELECT false
$fn$;
REVOKE ALL ON FUNCTION forge_agent.main_merge_admissible(text,text,text,uuid,uuid) FROM PUBLIC;

CREATE FUNCTION forge_coding_reconciler_api.merge_observed_base(p_id uuid,p_token uuid,p_base text)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE a forge_agent.coding_workflow_actions%ROWTYPE; project text; owner_scope text:=current_setting('forge.coding_owner',true);
BEGIN
    SELECT project_alias INTO project FROM forge_agent.coding_workflow_actions WHERE action_id=p_id AND owner_id=owner_scope;
    IF NOT FOUND THEN RETURN false; END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(owner_scope||E'\n'||project,2026111901));
    SELECT * INTO a FROM forge_agent.coding_workflow_actions
     WHERE owner_id=current_setting('forge.coding_owner',true) AND action_id=p_id AND kind='merge' FOR UPDATE;
    IF NOT FOUND OR p_token IS NULL OR p_base IS NULL OR a.intent->>'expected_main' IS DISTINCT FROM p_base THEN
        RETURN false;
    END IF;
    IF EXISTS (SELECT FROM forge_agent.main_merge_observations
                WHERE (action_id,lease_token,expected_main)=(p_id,p_token,p_base)) THEN RETURN true; END IF;
    IF NOT forge_coding_reconciler_api.merge_renew(p_id,p_token) THEN RETURN false; END IF;
    INSERT INTO forge_agent.main_merge_observations(action_id,lease_token,expected_main) VALUES(p_id,p_token,p_base);
    UPDATE forge_agent.coding_workflow_actions SET status='pending',lease_expires_at=clock_timestamp(),updated_at=clock_timestamp()
     WHERE action_id=p_id AND lease_token=p_token;
    RETURN true;
END;
$fn$;
REVOKE ALL ON FUNCTION forge_coding_reconciler_api.merge_observed_base(uuid,uuid,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.merge_observed_base(uuid,uuid,text) TO forge_coding_reconciler;

CREATE FUNCTION forge_coding_reconciler_api.merge_claim_v2(p_worker text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE observation_only boolean; candidate record;a forge_agent.coding_workflow_actions%ROWTYPE;w forge_agent.coding_workflows%ROWTYPE;p forge_agent.coding_publications%ROWTYPE;q forge_agent.coding_reviews%ROWTYPE;
BEGIN
 IF p_worker IS NULL OR p_worker!~'^[A-Za-z0-9_.-]{1,64}$' THEN RAISE EXCEPTION 'Invalid merge worker' USING ERRCODE='22023';END IF;
 FOR candidate IN SELECT x.action_id,x.owner_id,x.project_alias,x.workflow_id FROM forge_agent.coding_workflow_actions x
 WHERE x.owner_id=current_setting('forge.coding_owner',true) AND x.kind='merge' AND(x.status='pending' OR(x.status='leased' AND x.lease_expires_at<=clock_timestamp()))
 AND forge_agent.coding_workflow_merge_authorized(x.action_id) ORDER BY x.created_at,x.action_id LOOP
  -- Same project lock order as owner/coordinator admission; acquire before row locks.
  IF NOT forge_agent.main_merge_admissible(candidate.owner_id,candidate.project_alias,'native',candidate.action_id,candidate.workflow_id,true) THEN CONTINUE;END IF;
  IF EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions other WHERE other.owner_id=candidate.owner_id AND other.project_alias=candidate.project_alias AND other.kind='merge' AND other.status IN('leased','needs_reconcile') AND other.action_id<>candidate.action_id) THEN CONTINUE;END IF;
  SELECT * INTO a FROM forge_agent.coding_workflow_actions x WHERE x.action_id=candidate.action_id
   AND(x.status='pending' OR(x.status='leased' AND x.lease_expires_at<=clock_timestamp())) AND forge_agent.coding_workflow_merge_authorized(x.action_id) FOR UPDATE SKIP LOCKED;
  IF FOUND AND forge_agent.main_merge_admissible(a.owner_id,a.project_alias,'native',a.action_id,a.workflow_id,true) THEN EXIT; END IF;
  a.action_id := NULL;
 END LOOP;
 IF a.action_id IS NULL THEN RETURN NULL;END IF;
 observation_only := a.intent IS NOT NULL AND NOT forge_agent.native_merge_base_confirmed(a);
 UPDATE forge_agent.coding_workflow_actions SET status='leased',worker_id=p_worker,lease_token=gen_random_uuid(),lease_expires_at=clock_timestamp()+interval '60 seconds',updated_at=clock_timestamp() WHERE action_id=a.action_id RETURNING * INTO a;
 SELECT * INTO w FROM forge_agent.coding_workflows WHERE workflow_id=a.workflow_id;
 SELECT * INTO p FROM forge_agent.coding_publications WHERE publication_id=a.source_publication_id;
 SELECT * INTO q FROM forge_agent.coding_reviews WHERE review_id=p.review_id;
 RETURN jsonb_build_object('merge_id',a.action_id,'workflow_id',a.workflow_id,'task_id',p.task_id,'project_alias',a.project_alias,'lease_token',a.lease_token,
 'candidate_commit',q.candidate_commit,'review_id',q.review_id,'gate_manifest_sha256',q.gate_manifest_sha256,'target_publication_id',coalesce(p.parent_publication_id,p.publication_id),
 'source_publication_id',p.publication_id,'pr_url',p.pr_url,'branch',p.branch,'merge_method','merge','required_hosted_checks',w.snapshot->'repair_policy'->'required_hosted_checks','policy_digest',w.policy_digest,'intent',a.intent,'observation_only',observation_only);
END;$fn$;
REVOKE ALL ON FUNCTION forge_coding_reconciler_api.merge_claim_v2(text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.merge_claim_v2(text) TO forge_coding_reconciler;

CREATE FUNCTION forge_coding_reconciler_api.external_delivery_claim_v2(p_owner text,p_worker text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE observation_only boolean; a forge_external_workflow.actions%ROWTYPE;
BEGIN
 IF p_worker IS NULL OR p_worker!~'^[A-Za-z0-9_.-]{1,64}$' THEN RAISE EXCEPTION 'Invalid delivery worker' USING ERRCODE='22023';END IF;
 PERFORM 1 FROM forge_external_workflow.delivery_grants WHERE worker_role=session_user AND owner_id=p_owner AND enabled FOR SHARE;
 IF NOT FOUND THEN RAISE EXCEPTION 'Delivery scope denied' USING ERRCODE='42501';END IF;
 SELECT x.* INTO a FROM forge_external_workflow.actions x JOIN forge_external_workflow.workflows w USING(workflow_id)
 WHERE x.owner_id=p_owner AND(x.kind='cancel' OR(w.enabled AND w.phase NOT IN('completed','cancelled','escalated') AND w.revision=x.workflow_revision))
 AND(x.status='queued' OR(x.status='leased' AND x.lease_until<=clock_timestamp())) AND x.poll_after<=clock_timestamp() AND x.deadline_at>clock_timestamp() AND x.generation<10000
 AND EXISTS(SELECT FROM forge_external_workflow.delivery_grants g WHERE g.worker_role=session_user AND(g.owner_id,g.project_alias)=(x.owner_id,x.project_alias) AND g.enabled)
 AND(x.kind='cancel' OR EXISTS(SELECT FROM forge_external_agent.scope_grants g WHERE(g.owner_id,g.project_alias,g.profile_alias)=(w.owner_id,w.project_alias,w.author_profile) AND g.enabled))
 AND CASE WHEN x.kind='merge' THEN forge_agent.main_merge_admissible(x.owner_id,x.project_alias,'external',x.action_id,x.workflow_id,true) ELSE true END
 ORDER BY x.created_at,x.action_id FOR UPDATE OF x,w SKIP LOCKED LIMIT 1;
 IF NOT FOUND THEN RETURN NULL;END IF;
 IF a.kind='merge' AND NOT forge_agent.main_merge_admissible(a.owner_id,a.project_alias,'external',a.action_id,a.workflow_id,true) THEN RETURN NULL;END IF;
 observation_only := a.kind='merge' AND a.generation>0 AND NOT forge_agent.external_merge_base_confirmed(a);
 PERFORM forge_external_workflow.delivery_lock(a.action_id);
 UPDATE forge_external_workflow.actions SET status='leased',generation=generation+1,lease_token=gen_random_uuid(),lease_role=session_user,lease_until=least(clock_timestamp()+interval '90 seconds',deadline_at),updated_at=clock_timestamp() WHERE action_id=a.action_id RETURNING * INTO a;
 RETURN jsonb_build_object('action_id',a.action_id,'workflow_id',a.workflow_id,'project_alias',a.project_alias,'kind',a.kind,'generation',a.generation,'token',a.lease_token,'lease_until',to_char(a.lease_until AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'request',a.intent||jsonb_build_object('previous_receipt',coalesce(a.result->'receipt','{}'::jsonb),'observation_only',observation_only));
END;
$fn$;
REVOKE ALL ON FUNCTION forge_coding_reconciler_api.external_delivery_claim_v2(text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.external_delivery_claim_v2(text,text) TO forge_coding_reconciler;

