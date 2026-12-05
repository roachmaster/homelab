-- Runtime source promotion has an explicit repository grant independent of the
-- historical portal activation grant. Merely observing main grants no Git write.
CREATE TABLE forge_agent.release_ref_grants (
    worker_role name NOT NULL, owner_id text NOT NULL, project_alias text NOT NULL,
    repository text NOT NULL, enabled boolean NOT NULL DEFAULT false,
    PRIMARY KEY (worker_role,owner_id,project_alias,repository),
    FOREIGN KEY (owner_id,project_alias) REFERENCES forge_agent.delivery_projects
);
-- Once a source observer has seen a real release, automatic create-only is closed.
CREATE TABLE forge_agent.release_ref_presence (
    owner_id text NOT NULL, project_alias text NOT NULL, repository text NOT NULL,
    first_observed_ref text NOT NULL CHECK (first_observed_ref ~ '^[0-9a-f]{40}$'),
    PRIMARY KEY(owner_id,project_alias,repository),
    FOREIGN KEY(owner_id,project_alias) REFERENCES forge_agent.delivery_projects
);
CREATE TABLE forge_agent.release_ref_attempts (
    verification_id uuid NOT NULL REFERENCES forge_agent.main_release_candidates,
    attempt integer NOT NULL CHECK (attempt BETWEEN 1 AND 3),
    token uuid PRIMARY KEY, worker_role name NOT NULL, lease_until timestamptz NOT NULL,
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    retry_after timestamptz NOT NULL DEFAULT clock_timestamp(),
    status text NOT NULL CHECK (status IN ('running','retry','uncertain','exhausted','confirmed','superseded')),
    starting_ref text CHECK (starting_ref ~ '^[0-9a-f]{40}$'),
    settled_at timestamptz, confirmed_at timestamptz,
    observed_ref text CHECK (observed_ref ~ '^[0-9a-f]{40}$'),
    diagnostic text CHECK (diagnostic IN ('preflight_unavailable','remote_unavailable','different_ref','main_changed','accepted','included'))
);
-- Both discovery and admission use the same protected receipt predicates.
CREATE FUNCTION forge_agent.eligible_release_refs(p_owner text,p_project text,p_repository text)
RETURNS SETOF forge_agent.main_release_candidates LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
 SELECT c.* FROM forge_agent.main_release_candidates c
 JOIN forge_agent.delivery_ledger l USING(verification_id)
 WHERE (c.owner_id,c.project_alias,c.repository)=(p_owner,p_project,p_repository)
   AND l.verification_status='passed' AND l.verification_receipt=c.passing_receipt
   AND c.passing_receipt @> jsonb_build_object('expected_main',c.commit_sha,'candidate_commit',c.commit_sha,'candidate_tree',c.tree_sha,
       'result','SUCCESS','cleanup_confirmed',true,'branch_scope','main','gate_manifest_sha256','forge-sdlc-jenkins-v4:main',
       'verification_profile','forge-sdlc-jenkins-v4')
   AND c.passing_receipt->>'check_receipt_sha256' ~ '^[0-9a-f]{64}$'
   AND c.passing_receipt->>'action_id' ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
   AND NOT EXISTS(SELECT FROM forge_agent.release_build_orders q WHERE q.verification_id=c.verification_id)
$sql$;
REVOKE ALL ON FUNCTION forge_agent.eligible_release_refs(text,text,text) FROM PUBLIC;
REVOKE ALL ON forge_agent.release_ref_grants, forge_agent.release_ref_attempts, forge_agent.release_ref_presence FROM PUBLIC;
DO $acl$
BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_agent.release_ref_grants, forge_agent.release_ref_attempts, forge_agent.release_ref_presence FROM muse_events;
    END IF;
END; $acl$;

CREATE INDEX release_ref_attempt_history ON forge_agent.release_ref_attempts(verification_id,started_at DESC);
-- A new main observation may arrive while a passing release candidate waits.
-- Only immutable accepted candidates are eligible; Git checks ancestry again.
CREATE FUNCTION forge_coding_reconciler_api.next_release_ref(p_project text,p_repository text)
RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
    SELECT jsonb_build_object('commit',c.commit_sha,'tree',c.tree_sha)
      FROM forge_agent.eligible_release_refs(current_setting('forge.coding_owner',true),p_project,p_repository) c
      LEFT JOIN LATERAL(SELECT t.status,t.retry_after,t.lease_until FROM forge_agent.release_ref_attempts t
          WHERE t.verification_id=c.verification_id ORDER BY t.started_at DESC,t.token LIMIT 1) a ON true
     WHERE (c.owner_id,c.project_alias,c.repository)=(current_setting('forge.coding_owner',true),p_project,p_repository)
       AND EXISTS(SELECT FROM forge_agent.release_ref_grants g WHERE (g.worker_role,g.owner_id,g.project_alias,g.repository)=
                  (session_user,c.owner_id,c.project_alias,c.repository) AND g.enabled)
       AND forge_agent.delivery_capable(p_project,'observe') AND forge_agent.delivery_verify_granted(p_project)
       AND (a.status IS NULL OR (a.status NOT IN ('confirmed','superseded') AND a.retry_after<=statement_timestamp()
             AND (a.status<>'running' OR a.lease_until<=statement_timestamp())))
     ORDER BY c.observed_at,c.verification_id LIMIT 1
$sql$;

CREATE FUNCTION forge_coding_reconciler_api.claim_release_ref(p_project text,p_repository text,p_commit text,p_tree text,p_previous text,p_token uuid)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE scoped_owner text:=current_setting('forge.coding_owner',true); picked uuid; last_try forge_agent.release_ref_attempts%ROWTYPE;
BEGIN
    IF p_token IS NULL OR (p_previous IS NOT NULL AND p_previous !~ '^[0-9a-f]{40}$') THEN
        RAISE EXCEPTION 'Invalid release attempt' USING ERRCODE='22023';
    END IF;
    IF NOT forge_agent.delivery_capable(p_project,'observe') OR NOT forge_agent.delivery_verify_granted(p_project)
      OR NOT EXISTS(SELECT FROM forge_agent.release_ref_grants g WHERE (g.worker_role,g.owner_id,g.project_alias,g.repository)=
                  (session_user,scoped_owner,p_project,p_repository) AND g.enabled) THEN RETURN false; END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(scoped_owner||E'\n'||p_project,2026111901));
    SELECT c.verification_id INTO picked FROM forge_agent.eligible_release_refs(current_setting('forge.coding_owner',true),p_project,p_repository) c
     WHERE (c.owner_id,c.project_alias,c.repository,c.commit_sha,c.tree_sha)=(scoped_owner,p_project,p_repository,p_commit,p_tree)
       AND (p_previous IS NOT NULL OR (c.release_baseline IS NULL AND NOT EXISTS(
           SELECT FROM forge_agent.release_ref_presence h WHERE (h.owner_id,h.project_alias,h.repository)=
               (c.owner_id,c.project_alias,c.repository)) AND NOT EXISTS(
           SELECT FROM forge_agent.main_release_candidates earlier WHERE (earlier.owner_id,earlier.project_alias,earlier.repository)=
               (c.owner_id,c.project_alias,c.repository) AND earlier.release_baseline IS NOT NULL) AND NOT EXISTS(
           SELECT FROM forge_agent.release_build_orders q WHERE (q.owner_id,q.project_alias,q.repository)=
               (c.owner_id,c.project_alias,c.repository))));
    IF picked IS NULL THEN RETURN false; END IF;
    IF p_previous IS NOT NULL THEN
        INSERT INTO forge_agent.release_ref_presence VALUES(scoped_owner,p_project,p_repository,p_previous) ON CONFLICT DO NOTHING;
    END IF;
    -- Never give an older still-running writer and the new candidate concurrent permission.
    IF EXISTS(SELECT FROM forge_agent.release_ref_attempts a JOIN forge_agent.main_release_candidates c USING(verification_id)
        WHERE (c.owner_id,c.project_alias,c.repository)=(scoped_owner,p_project,p_repository)
        AND a.status='running' AND a.lease_until>clock_timestamp()) THEN RETURN false; END IF;
    SELECT * INTO last_try FROM forge_agent.release_ref_attempts
        WHERE verification_id=picked ORDER BY started_at DESC,token LIMIT 1;
    IF FOUND THEN
        IF last_try.status IN ('confirmed','superseded') OR last_try.retry_after>clock_timestamp() THEN RETURN false; END IF;
        IF last_try.status='running' THEN
            UPDATE forge_agent.release_ref_attempts SET status=CASE WHEN attempt=3 THEN 'exhausted' ELSE 'uncertain' END,
                retry_after=clock_timestamp()+CASE WHEN attempt=3 THEN interval '30 minutes' ELSE interval '0 seconds' END,
                diagnostic='remote_unavailable' WHERE token=last_try.token;
            IF last_try.attempt=3 THEN RETURN false; END IF;
        END IF;
    END IF;
    INSERT INTO forge_agent.release_ref_attempts(verification_id,attempt,token,worker_role,lease_until,status,starting_ref)
        VALUES(picked,CASE WHEN last_try.token IS NULL OR last_try.status='exhausted' THEN 1
            WHEN last_try.diagnostic='preflight_unavailable' THEN last_try.attempt ELSE last_try.attempt+1 END,
            p_token,session_user,clock_timestamp()+interval '5 minutes','running',p_previous);
    RETURN true;
END; $sql$;

CREATE FUNCTION forge_coding_reconciler_api.finish_release_ref(p_project text,p_repository text,p_commit text,p_token uuid,p_observed text,p_diagnostic text)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE scoped_owner text:=current_setting('forge.coding_owner',true); saved uuid;
BEGIN
    IF p_diagnostic IS NULL OR p_diagnostic NOT IN ('preflight_unavailable','remote_unavailable','different_ref','main_changed','accepted','included')
       OR (p_observed IS NOT NULL AND p_observed !~ '^[0-9a-f]{40}$')
       OR (p_diagnostic='accepted' AND p_observed IS DISTINCT FROM p_commit)
       OR (p_diagnostic='included' AND (p_observed IS NULL OR p_observed=p_commit)) THEN
        RAISE EXCEPTION 'Invalid release observation' USING ERRCODE='22023';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(scoped_owner||E'\n'||p_project,2026111901));
    IF EXISTS(SELECT FROM forge_agent.release_ref_attempts a JOIN forge_agent.main_release_candidates c USING(verification_id)
        WHERE a.token=p_token AND a.worker_role=session_user AND a.settled_at IS NOT NULL
          AND (c.owner_id,c.project_alias,c.repository,c.commit_sha)=(scoped_owner,p_project,p_repository,p_commit)
          AND a.diagnostic=p_diagnostic AND a.observed_ref IS NOT DISTINCT FROM p_observed) THEN RETURN true; END IF;
    UPDATE forge_agent.release_ref_attempts a SET observed_ref=p_observed,diagnostic=p_diagnostic,
        settled_at=clock_timestamp(), confirmed_at=CASE WHEN p_diagnostic='accepted' THEN clock_timestamp() END,
        status=CASE WHEN p_diagnostic='accepted' THEN 'confirmed' WHEN p_diagnostic IN ('included','main_changed') THEN 'superseded'
             WHEN p_diagnostic='preflight_unavailable' THEN 'retry' WHEN a.attempt=3 THEN 'exhausted'
             WHEN p_diagnostic='remote_unavailable' THEN 'uncertain' ELSE 'retry' END,
        retry_after=clock_timestamp()+CASE WHEN a.attempt=3 AND p_diagnostic IN ('remote_unavailable','different_ref') THEN interval '30 minutes'
             ELSE interval '0 seconds' END
      FROM forge_agent.main_release_candidates c
     WHERE a.verification_id=c.verification_id AND (c.owner_id,c.project_alias,c.repository,c.commit_sha)=
           (scoped_owner,p_project,p_repository,p_commit)
       AND a.token=p_token AND a.worker_role=session_user AND a.status='running' AND a.lease_until>clock_timestamp()
     RETURNING a.verification_id INTO saved;
    IF saved IS NULL THEN RETURN false; END IF;
    IF p_observed IS NOT NULL THEN
        INSERT INTO forge_agent.release_ref_presence VALUES(scoped_owner,p_project,p_repository,p_observed) ON CONFLICT DO NOTHING;
    END IF;
    IF p_diagnostic='accepted' AND NOT forge_coding_reconciler_api.observe_promoted_build(p_project,p_repository,p_commit) THEN
        RAISE EXCEPTION 'Missing release build identity' USING ERRCODE='22023';
    END IF;
    RETURN true;
END; $sql$;
-- A read-only re-observation can settle the lost reply of a live or expired writer.
CREATE FUNCTION forge_coding_reconciler_api.reconcile_promoted_ref(p_project text,p_repository text,p_commit text,p_on_main boolean)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE scoped_owner text:=current_setting('forge.coding_owner',true);
BEGIN
    IF NOT forge_agent.delivery_capable(p_project,'observe') OR NOT forge_agent.delivery_verify_granted(p_project)
       THEN RAISE EXCEPTION 'Release observation scope denied' USING ERRCODE='42501'; END IF;
    IF NOT EXISTS(SELECT FROM forge_agent.delivery_projects d WHERE (d.owner_id,d.project_alias,d.repository)=
           (scoped_owner,p_project,p_repository)) THEN RETURN false; END IF;
    IF (p_commit ~ '^[0-9a-f]{40}$') IS DISTINCT FROM true THEN RAISE EXCEPTION 'Invalid observed release ref' USING ERRCODE='22023'; END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(current_setting('forge.coding_owner',true)||E'\n'||p_project,2026111901));
    INSERT INTO forge_agent.release_ref_presence VALUES(scoped_owner,p_project,p_repository,p_commit) ON CONFLICT DO NOTHING;
    IF p_on_main IS DISTINCT FROM true THEN RETURN false; END IF;
    IF NOT EXISTS(SELECT FROM forge_agent.eligible_release_refs(scoped_owner,p_project,p_repository) c WHERE c.commit_sha=p_commit) THEN
        RETURN EXISTS(SELECT FROM forge_agent.release_build_orders q WHERE (q.owner_id,q.project_alias,q.repository,q.promoted_commit)=
            (scoped_owner,p_project,p_repository,p_commit));
    END IF;
    IF NOT forge_coding_reconciler_api.observe_promoted_build(p_project,p_repository,p_commit) THEN RETURN false; END IF;
    UPDATE forge_agent.release_ref_attempts a SET status='confirmed',confirmed_at=clock_timestamp(),
        diagnostic=CASE WHEN a.status='running' THEN 'accepted' ELSE a.diagnostic END,
        observed_ref=CASE WHEN a.status='running' THEN p_commit ELSE a.observed_ref END,
        settled_at=CASE WHEN a.status='running' THEN clock_timestamp() ELSE a.settled_at END
       FROM forge_agent.main_release_candidates c
      WHERE a.verification_id=c.verification_id AND (c.owner_id,c.project_alias,c.repository,c.commit_sha)=
            (current_setting('forge.coding_owner',true),p_project,p_repository,p_commit)
        AND a.token=(SELECT t.token FROM forge_agent.release_ref_attempts t WHERE t.verification_id=c.verification_id
                  ORDER BY t.started_at DESC,t.token LIMIT 1) AND a.status IN ('running','uncertain','exhausted','retry');
    RETURN true;
END; $sql$;
-- M78 remains available to older readers. This observer ignores closed or unsupported candidates.
CREATE FUNCTION forge_coding_reconciler_api.observe_release_work(p_project text,p_repository text,p_commit text,p_tree text,p_expected text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE observation jsonb;
BEGIN
    observation:=forge_coding_reconciler_api.observe_release_target(p_project,p_repository,p_commit,p_tree,p_expected);
    RETURN observation||jsonb_build_object('release_build_due',observation->'candidate_due'='true'::jsonb OR EXISTS(
        SELECT FROM forge_agent.eligible_release_refs(current_setting('forge.coding_owner',true),p_project,p_repository) c
        WHERE NOT EXISTS(SELECT FROM forge_agent.release_ref_attempts a WHERE a.verification_id=c.verification_id
            AND a.status IN ('confirmed','superseded'))));
END; $sql$;
REVOKE ALL ON FUNCTION forge_coding_reconciler_api.observe_release_work(text,text,text,text,text), forge_coding_reconciler_api.next_release_ref(text,text), forge_coding_reconciler_api.reconcile_promoted_ref(text,text,text,boolean),
    forge_coding_reconciler_api.claim_release_ref(text,text,text,text,text,uuid),
    forge_coding_reconciler_api.finish_release_ref(text,text,text,uuid,text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.observe_release_work(text,text,text,text,text), forge_coding_reconciler_api.next_release_ref(text,text), forge_coding_reconciler_api.reconcile_promoted_ref(text,text,text,boolean),
    forge_coding_reconciler_api.claim_release_ref(text,text,text,text,text,uuid),
    forge_coding_reconciler_api.finish_release_ref(text,text,text,uuid,text,text) TO forge_coding_reconciler;
