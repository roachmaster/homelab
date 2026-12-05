-- Queue an immutable build identity only after the protected source observer
-- sees that exact candidate on refs/heads/release. Consumers must still
-- reproduce the smoke-tested bytes before they can announce distribution.
CREATE TABLE forge_agent.release_build_orders (
    verification_id uuid PRIMARY KEY REFERENCES forge_agent.main_release_candidates,
    owner_id text NOT NULL, project_alias text NOT NULL, repository text NOT NULL,
    promoted_commit text NOT NULL CHECK (promoted_commit ~ '^[0-9a-f]{40}$'),
    promoted_tree text NOT NULL CHECK (promoted_tree ~ '^[0-9a-f]{40}$'),
    main_action uuid NOT NULL,
    receipt_sha256 text NOT NULL CHECK (receipt_sha256 ~ '^[0-9a-f]{64}$'),
    gate_contract text NOT NULL CHECK (gate_contract='forge-sdlc-jenkins-v4:main'),
    enqueued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(owner_id,project_alias,repository,promoted_commit)
);
REVOKE ALL ON forge_agent.release_build_orders FROM PUBLIC;
DO $acl$
BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_agent.release_build_orders FROM muse_events;
    END IF;
END; $acl$;

CREATE FUNCTION forge_coding_reconciler_api.observe_release_distribution(p_project text,p_repository text,p_commit text,p_tree text,p_expected text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE observation jsonb;
BEGIN
    observation := forge_coding_reconciler_api.observe_release_target(p_project,p_repository,p_commit,p_tree,p_expected);
    RETURN observation || jsonb_build_object('release_build_due',observation->'candidate_due'='true'::jsonb OR EXISTS (
        SELECT FROM forge_agent.main_release_candidates c
         WHERE (c.owner_id,c.project_alias,c.repository)=(current_setting('forge.coding_owner',true),p_project,p_repository)
           AND NOT EXISTS (SELECT FROM forge_agent.release_build_orders q WHERE q.verification_id=c.verification_id)
    ));
END; $sql$;

CREATE FUNCTION forge_coding_reconciler_api.observe_promoted_build(p_project text,p_repository text,p_promoted text)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $sql$
DECLARE scoped_owner text:=current_setting('forge.coding_owner',true); c forge_agent.main_release_candidates%ROWTYPE;
BEGIN
    IF NOT forge_agent.delivery_capable(p_project,'observe') OR NOT forge_agent.delivery_verify_granted(p_project) THEN
        RAISE EXCEPTION 'Release observation scope denied' USING ERRCODE='42501';
    END IF;
    IF (p_promoted ~ '^[0-9a-f]{40}$') IS DISTINCT FROM true THEN
        RAISE EXCEPTION 'Invalid release tip' USING ERRCODE='22023';
    END IF;
    SELECT candidate.* INTO c FROM forge_agent.main_release_candidates candidate
      WHERE (candidate.owner_id,candidate.project_alias,candidate.repository,candidate.commit_sha)=
            (scoped_owner,p_project,p_repository,p_promoted);
    IF NOT FOUND THEN RETURN false; END IF;
    IF c.passing_receipt->>'candidate_commit' IS DISTINCT FROM c.commit_sha OR
       c.passing_receipt->>'candidate_tree' IS DISTINCT FROM c.tree_sha OR
       c.passing_receipt->>'result' IS DISTINCT FROM 'SUCCESS' OR
       c.passing_receipt->'cleanup_confirmed' IS DISTINCT FROM 'true'::jsonb OR
       (c.passing_receipt->>'check_receipt_sha256' ~ '^[0-9a-f]{64}$') IS DISTINCT FROM true OR
       c.passing_receipt->>'gate_manifest_sha256' IS DISTINCT FROM 'forge-sdlc-jenkins-v4:main' OR
       c.passing_receipt->>'branch_scope' IS DISTINCT FROM 'main' OR
       c.passing_receipt->>'expected_main' IS DISTINCT FROM c.commit_sha OR
       c.passing_receipt->>'verification_profile' IS DISTINCT FROM 'forge-sdlc-jenkins-v4' OR
       (c.passing_receipt->>'action_id' ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$') IS DISTINCT FROM true THEN
        RAISE EXCEPTION 'Incomplete passing main receipt for release build' USING ERRCODE='22023';
    END IF;
    INSERT INTO forge_agent.release_build_orders(verification_id,owner_id,project_alias,repository,promoted_commit,promoted_tree,
        main_action,receipt_sha256,gate_contract) VALUES
        (c.verification_id,c.owner_id,c.project_alias,c.repository,c.commit_sha,c.tree_sha,
         (c.passing_receipt->>'action_id')::uuid,c.passing_receipt->>'check_receipt_sha256',c.passing_receipt->>'gate_manifest_sha256')
        ON CONFLICT(verification_id) DO NOTHING;
    RETURN true;
END; $sql$;
REVOKE ALL ON FUNCTION forge_coding_reconciler_api.observe_release_distribution(text,text,text,text,text),
    forge_coding_reconciler_api.observe_promoted_build(text,text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.observe_release_distribution(text,text,text,text,text),
    forge_coding_reconciler_api.observe_promoted_build(text,text,text) TO forge_coding_reconciler;
