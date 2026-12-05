-- Both production claim APIs share one durable project reservation.
-- A missing release ref is distinct from an unavailable observation. The
-- protected observer records absence only after a successful exact-ref query.
CREATE TABLE forge_agent.main_release_candidates (
    verification_id uuid PRIMARY KEY REFERENCES forge_agent.delivery_ledger,
    owner_id text NOT NULL, project_alias text NOT NULL, repository text NOT NULL,
    release_baseline text CHECK(release_baseline ~ '^[0-9a-f]{40}$'),
    commit_sha text NOT NULL CHECK(commit_sha ~ '^[0-9a-f]{40}$'),
    tree_sha text NOT NULL CHECK(tree_sha ~ '^[0-9a-f]{40}$'),
    passing_receipt jsonb NOT NULL CHECK(jsonb_typeof(passing_receipt)='object'),
    observed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
REVOKE ALL ON forge_agent.main_release_candidates FROM PUBLIC;
-- The optional reader has a historical default SELECT grant on future tables.
-- Keep the exact historical allowlist, including its explicitly permitted CI
-- receipt tables, without exposing writer leases or control-side evidence.
DO $reader$
BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_agent.main_verification_retries,forge_agent.jetstream_relay_owners,
            forge_agent.jetstream_outbox,forge_agent.workspace_sync,forge_agent.workspace_main_target,
            forge_agent.workspace_merge_wakeups,forge_agent.workspace_job_orders,forge_agent.retired_dispatch,
            forge_agent.main_release_candidates FROM muse_events;
    END IF;
END;
$reader$;

CREATE FUNCTION forge_coding_reconciler_api.observe_release_target(p_project text,p_repository text,p_commit text,p_tree text,p_expected text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE observed jsonb;
BEGIN
    observed := forge_coding_reconciler_api.delivery_observe(p_project,p_repository,p_commit,p_tree,p_expected);
    RETURN observed || jsonb_build_object('candidate_due',EXISTS
        (SELECT FROM forge_agent.delivery_ledger d WHERE d.verification_id=(observed->>'verification_id')::uuid
           AND d.verification_status='passed' AND d.verification_receipt IS NOT NULL AND d.superseded_by IS NULL
           AND NOT EXISTS (SELECT FROM forge_agent.main_release_candidates c WHERE c.verification_id=d.verification_id)));
END;
$fn$;
CREATE FUNCTION forge_coding_reconciler_api.record_release_candidate(p_project text,p_repository text,p_verification uuid,p_commit text,p_tree text,p_baseline text)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE scoped_owner text:=current_setting('forge.coding_owner',true); d forge_agent.delivery_ledger%ROWTYPE;
BEGIN
    IF NOT forge_agent.delivery_capable(p_project,'observe') OR NOT forge_agent.delivery_verify_granted(p_project) THEN
        RAISE EXCEPTION 'Release observation scope denied' USING ERRCODE='42501';
    END IF;
    IF p_baseline IS NOT NULL AND p_baseline !~ '^[0-9a-f]{40}$' THEN
        RAISE EXCEPTION 'Invalid release baseline' USING ERRCODE='22023';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(scoped_owner||E'\n'||p_project,2026111901));
    SELECT l.* INTO d FROM forge_agent.delivery_project_main_heads h
      JOIN forge_agent.delivery_ledger l ON l.verification_id=h.verification_id
      WHERE (h.owner_id,h.project_alias,h.repository,h.verification_id,h.commit_sha,h.tree_sha)=
            (scoped_owner,p_project,p_repository,p_verification,p_commit,p_tree)
        AND (l.owner_id,l.project_alias,l.commit_sha,l.tree_sha)=(scoped_owner,p_project,p_commit,p_tree)
        AND l.superseded_by IS NULL AND l.verification_status='passed'
        AND l.verification_receipt->>'result'='SUCCESS'
        AND l.verification_receipt->'cleanup_confirmed'='true'::jsonb
        AND l.verification_receipt->>'candidate_commit'=p_commit AND l.verification_receipt->>'candidate_tree'=p_tree
      FOR SHARE OF h,l;
    IF NOT FOUND THEN RETURN false; END IF;
    INSERT INTO forge_agent.main_release_candidates(verification_id,owner_id,project_alias,repository,release_baseline,commit_sha,tree_sha,passing_receipt)
      VALUES(p_verification,scoped_owner,p_project,p_repository,p_baseline,p_commit,p_tree,d.verification_receipt)
      ON CONFLICT (verification_id) DO NOTHING;
    -- A subsequent release movement is reconciled by the promotion worker;
    -- the first recorded verified delta remains immutable.
    RETURN true;
END;
$fn$;
REVOKE ALL ON FUNCTION forge_coding_reconciler_api.observe_release_target(text,text,text,text,text),
    forge_coding_reconciler_api.record_release_candidate(text,text,uuid,text,text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.observe_release_target(text,text,text,text,text),
    forge_coding_reconciler_api.record_release_candidate(text,text,uuid,text,text,text) TO forge_coding_reconciler;

CREATE FUNCTION forge_agent.main_merge_admissible(p_owner text,p_project text,p_lane text,p_action uuid,p_workflow uuid)
RETURNS boolean LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,pg_temp AS $fn$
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
                  AND (a.status IN ('leased','needs_reconcile') OR (a.status='pending' AND a.intent IS NOT NULL)))
       OR EXISTS (SELECT FROM forge_external_workflow.actions a
                   WHERE (a.owner_id,a.project_alias)=(p_owner,p_project) AND a.kind='merge'
                     AND (p_lane<>'external' OR a.action_id<>p_action)
                     AND (a.status='leased' OR (a.status='queued' AND a.generation>0)
                         OR (a.status='completed' AND a.result->>'status'='merged' AND NOT EXISTS
                             (SELECT FROM forge_agent.post_merge_verifications v
                               WHERE (v.owner_id,v.project_alias,v.source_kind,v.source_action_id)=
                                     (p_owner,p_project,'external',a.action_id))))) THEN
        RETURN false;
    END IF;

    -- Re-observe a possible earlier write even when main verification has
    -- started. Both claim responses mark resumed submissions observation-only.
    IF (p_lane='native' AND EXISTS (SELECT FROM forge_agent.coding_workflow_actions
         WHERE action_id=p_action AND intent IS NOT NULL AND status IN ('pending','leased')))
       OR (p_lane='external' AND EXISTS (SELECT FROM forge_external_workflow.actions
         WHERE action_id=p_action AND generation>0 AND status IN ('queued','leased'))) THEN
        RETURN true;
    END IF;
    -- The current protected head may come from a confirmed workflow or the
    -- independent main observer. A failure permits only its admitted repair
    -- root. A pass requires its receipt and durable release operation.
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
REVOKE ALL ON FUNCTION forge_agent.main_merge_admissible(text,text,text,uuid,uuid) FROM PUBLIC;

DO $patch$
DECLARE proc regprocedure; original text; updated text; definition text;
BEGIN
    proc := 'forge_coding_reconciler_api.merge_claim(text)'::regprocedure;
    SELECT prosrc,pg_get_functiondef(oid) INTO STRICT original,definition FROM pg_proc WHERE oid=proc;
    IF encode(sha256(convert_to(original,'UTF8')),'hex') <> '0c91b1759e851d8ac6c3699f7573c4bcdb4ac1ffa2ce958c55ce0d9b5ac1681a' THEN
        RAISE EXCEPTION 'Unrecognized predecessor for %',proc;
    END IF;
    updated := original;
    updated := replace(updated,$old$SELECT x.action_id,x.owner_id,x.project_alias FROM forge_agent.coding_workflow_actions x$old$,$new$SELECT x.action_id,x.owner_id,x.project_alias,x.workflow_id FROM forge_agent.coding_workflow_actions x$new$);
    updated := replace(updated,$old$IF NOT pg_try_advisory_xact_lock(hashtextextended(candidate.owner_id||E'\n'||candidate.project_alias,2026111901))$old$,$new$IF NOT forge_agent.main_merge_admissible(candidate.owner_id,candidate.project_alias,'native',candidate.action_id,candidate.workflow_id)$new$);
    updated := replace(updated,$old$'policy_digest',w.policy_digest,'intent',a.intent$old$,$new$'policy_digest',w.policy_digest,'intent',a.intent,'observation_only',a.intent IS NOT NULL$new$);
    IF encode(sha256(convert_to(updated,'UTF8')),'hex') <> 'e5282de43667a495ae8a7aaaf865e049e604e99b8518477b72d7cbc54e4a698f' THEN
        RAISE EXCEPTION 'Unexpected main admission patch for %',proc;
    END IF;
    EXECUTE replace(definition,original,updated);
    proc := 'forge_external_workflow_delivery_api.claim(text,text)'::regprocedure;
    SELECT prosrc,pg_get_functiondef(oid) INTO STRICT original,definition FROM pg_proc WHERE oid=proc;
    IF encode(sha256(convert_to(original,'UTF8')),'hex') <> '43e32dc8969c701f11d6be91c7c1e6dc13767f0a1447dadb49323bfbbdef27bc' THEN
        RAISE EXCEPTION 'Unrecognized predecessor for %',proc;
    END IF;
    updated := original;
    updated := replace(updated,$old$ ORDER BY x.created_at,x.action_id FOR UPDATE OF x,w SKIP LOCKED LIMIT 1;$old$,$new$ AND CASE WHEN x.kind='merge' THEN forge_agent.main_merge_admissible(x.owner_id,x.project_alias,'external',x.action_id,x.workflow_id) ELSE true END
 ORDER BY x.created_at,x.action_id FOR UPDATE OF x,w SKIP LOCKED LIMIT 1;$new$);
    updated := replace(updated,$old$jsonb_build_object('previous_receipt',coalesce(a.result->'receipt','{}'::jsonb))$old$,$new$jsonb_build_object('previous_receipt',coalesce(a.result->'receipt','{}'::jsonb),'observation_only',a.kind='merge' AND a.generation>1)$new$);
    IF encode(sha256(convert_to(updated,'UTF8')),'hex') <> '362c2ba28e77fe6f92e43d7a956181c7f1f5fb09d91abfb57f88d5010db0d0e4' THEN
        RAISE EXCEPTION 'Unexpected main admission patch for %',proc;
    END IF;
    EXECUTE replace(definition,original,updated);
END;
$patch$;
