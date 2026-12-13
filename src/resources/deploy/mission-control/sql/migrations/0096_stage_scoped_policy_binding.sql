-- Admission selects a management-enrolled policy for each stage/scope.
SET LOCAL ROLE forge_agent_owner;

CREATE TABLE forge_kernel.stage_policy_defaults (
    owner_id text NOT NULL,
    project_alias text NOT NULL,
    policy_scope text NOT NULL CHECK (policy_scope ~ '^[a-z][a-z0-9_.-]{1,63}$'),
    policy_digest text NOT NULL REFERENCES forge_kernel.frozen_policies (policy_digest),
    PRIMARY KEY (owner_id, project_alias, policy_scope)
);
REVOKE ALL ON forge_kernel.stage_policy_defaults FROM PUBLIC;

CREATE TABLE forge_kernel.orchestration_stage_policy_bindings (
    correlation_id uuid NOT NULL REFERENCES forge_kernel.orchestrations (correlation_id),
    policy_scope text NOT NULL CHECK (policy_scope ~ '^[a-z][a-z0-9_.-]{1,63}$'),
    policy_digest text NOT NULL REFERENCES forge_kernel.frozen_policies (policy_digest),
    root_policy_digest text NOT NULL REFERENCES forge_kernel.frozen_policies (policy_digest),
    PRIMARY KEY (correlation_id, policy_scope)
);

-- Carry forward the exact historical pin where M0092 used the Stage-1
-- policy as the root. Workflow snapshot pins cannot supply historical evidence.
INSERT INTO forge_kernel.orchestration_stage_policy_bindings
    (correlation_id, policy_scope, policy_digest, root_policy_digest)
SELECT o.correlation_id, fp.policy_kind, fp.policy_digest, o.policy_digest
  FROM forge_kernel.orchestrations o
  JOIN forge_kernel.frozen_policies fp ON fp.policy_digest = o.policy_digest
 WHERE fp.policy_kind = 'stage1_feature_merge';

ALTER TABLE forge_kernel.orchestration_stage_policy_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.orchestration_stage_policy_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY orchestration_stage_policy_binding_scope
    ON forge_kernel.orchestration_stage_policy_bindings
    USING (EXISTS (
        SELECT FROM forge_kernel.orchestrations o
         WHERE o.correlation_id = orchestration_stage_policy_bindings.correlation_id
    ));
REVOKE ALL ON forge_kernel.orchestration_stage_policy_bindings FROM PUBLIC;
GRANT SELECT ON forge_kernel.orchestration_stage_policy_bindings
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy;

CREATE FUNCTION forge_kernel._reject_stage_policy_binding_mutation()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    RAISE EXCEPTION 'admitted stage policy bindings are immutable' USING ERRCODE = '42501';
END;
$fn$;

REVOKE ALL ON FUNCTION forge_kernel._reject_stage_policy_binding_mutation() FROM PUBLIC;

CREATE TRIGGER orchestration_stage_policy_bindings_immutable
    BEFORE UPDATE OR DELETE OR TRUNCATE ON forge_kernel.orchestration_stage_policy_bindings
    FOR EACH STATEMENT EXECUTE FUNCTION forge_kernel._reject_stage_policy_binding_mutation();

-- Shared writers can install workflow snapshots. Stage authority can only
-- be installed by management, and its content cannot change after enrollment.
CREATE FUNCTION forge_kernel._protect_frozen_stage_policy()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    IF TG_OP <> 'INSERT' AND OLD.policy_kind = 'stage1_feature_merge' THEN
        RAISE EXCEPTION 'frozen Stage-1 policy is immutable' USING ERRCODE = '42501';
    END IF;
    IF TG_OP <> 'DELETE' AND NEW.policy_kind = 'stage1_feature_merge'
       AND (TG_OP <> 'INSERT' OR current_user <> 'forge_agent_owner') THEN
        RAISE EXCEPTION 'frozen Stage-1 policy requires management enrollment' USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$fn$;

REVOKE ALL ON FUNCTION forge_kernel._protect_frozen_stage_policy() FROM PUBLIC;
CREATE TRIGGER protect_frozen_stage_policy
    BEFORE INSERT OR UPDATE OR DELETE ON forge_kernel.frozen_policies
    FOR EACH ROW EXECUTE FUNCTION forge_kernel._protect_frozen_stage_policy();

CREATE FUNCTION forge_kernel._bind_admitted_stage_policies()
 RETURNS trigger
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    INSERT INTO forge_kernel.orchestration_stage_policy_bindings
        (correlation_id, policy_scope, policy_digest, root_policy_digest)
    SELECT NEW.correlation_id, configured.policy_scope, configured.policy_digest, NEW.policy_digest
      FROM forge_kernel.stage_policy_defaults configured
      JOIN forge_kernel.frozen_policies fp
        ON fp.policy_digest = configured.policy_digest
       AND fp.policy_kind = configured.policy_scope
     WHERE configured.owner_id = NEW.owner_id
       AND configured.project_alias = NEW.project_alias
       AND configured.policy_scope = 'stage1_feature_merge'
       AND EXISTS (
           SELECT FROM forge_kernel.frozen_policies root
            WHERE root.policy_digest = NEW.policy_digest
              AND root.policy_kind = 'workflow_snapshot'
       );
    RETURN NEW;
END;
$fn$;

REVOKE ALL ON FUNCTION forge_kernel._bind_admitted_stage_policies() FROM PUBLIC;
CREATE TRIGGER bind_admitted_stage_policies
    AFTER INSERT ON forge_kernel.orchestrations
    FOR EACH ROW
    WHEN (NEW.lifecycle_kind = 'coding_task' AND NEW.policy_digest IS NOT NULL)
    EXECUTE FUNCTION forge_kernel._bind_admitted_stage_policies();

CREATE OR REPLACE FUNCTION forge_kernel.append_stage1_evidence(
    p_correlation_id     uuid,
    p_expected_version   bigint,
    p_expected_last_seq  bigint,
    p_sub_event_id       uuid,
    p_node_name          text,
    p_claimed_actor      text,
    p_idempotency_key    text,
    p_causation_ids      uuid[],
    p_stage              text,
    p_locator            text,
    p_evidence_rule      text,
    p_suite              text,
    p_execution_profile  text,
    p_policy_version     text,
    p_candidate_tree_sha text,
    p_artifact_sha256    text,
    p_media_type         text,
    p_artifact_body      bytea,
    p_now                timestamptz
)
 RETURNS TABLE (
     next_version         bigint,
     next_seq             bigint,
     verifier_principal   text,
     verifier_db_role     text,
     frozen_policy_digest text
 )
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_owner        text;
    v_boundary     text;
    v_binding      forge_kernel.principal_session_bindings%ROWTYPE;
    v_orch         forge_kernel.orchestrations%ROWTYPE;
    v_policy       forge_kernel.frozen_policies%ROWTYPE;
    v_rule         jsonb;
    v_payload      jsonb;
    v_next_version bigint;
    v_next_seq     bigint;
BEGIN
    v_owner := pg_catalog.current_setting('forge.kernel_owner', true);
    v_boundary := pg_catalog.current_setting('forge.kernel_boundary', true);
    IF v_owner IS NULL
       OR pg_catalog.btrim(v_owner) = ''
       OR v_boundary NOT IN ('internal', 'external') THEN
        RAISE EXCEPTION 'Stage-1 evidence append requires forge.kernel_owner and forge.kernel_boundary'
            USING ERRCODE = '42501';
    END IF;

    IF p_correlation_id IS NULL
       OR p_sub_event_id IS NULL
       OR p_sub_event_id = '00000000-0000-0000-0000-000000000000'::uuid
       OR p_expected_version IS NULL OR p_expected_version < 1
       OR p_expected_last_seq IS NULL OR p_expected_last_seq < 1
       OR p_node_name IS NULL OR (p_node_name ~ '^[A-Za-z0-9_.:/-]{1,96}$') IS NOT TRUE
       OR p_idempotency_key IS NULL OR (p_idempotency_key ~ '^[A-Za-z0-9_.:/-]{1,128}$') IS NOT TRUE
       OR p_stage IS NULL OR (p_stage ~ '^[a-z][a-z0-9_.-]{0,63}$') IS NOT TRUE
       OR p_locator IS NULL
       OR pg_catalog.octet_length(p_locator) NOT BETWEEN 1 AND 512
       OR (p_locator ~ '^[!-~]+$') IS NOT TRUE
       OR p_evidence_rule IS NULL
       OR p_evidence_rule NOT IN ('unit_test_run', 'component_test_report')
       OR p_suite IS NULL OR pg_catalog.btrim(p_suite) = '' OR pg_catalog.octet_length(p_suite) > 128
       OR p_execution_profile IS NULL OR pg_catalog.btrim(p_execution_profile) = ''
       OR pg_catalog.octet_length(p_execution_profile) > 128
       OR p_policy_version IS NULL OR pg_catalog.btrim(p_policy_version) = ''
       OR pg_catalog.octet_length(p_policy_version) > 128
       OR p_candidate_tree_sha IS NULL
       OR (p_candidate_tree_sha ~ '^[0-9a-f]{40}$') IS NOT TRUE
       OR p_media_type IS NULL OR pg_catalog.btrim(p_media_type) = ''
       OR pg_catalog.octet_length(p_media_type) > 128
       OR p_artifact_body IS NULL
       OR pg_catalog.octet_length(p_artifact_body) NOT BETWEEN 1 AND 16384
       OR p_artifact_sha256 IS NULL
       OR p_artifact_sha256 IS DISTINCT FROM pg_catalog.encode(pg_catalog.sha256(p_artifact_body), 'hex')
       OR p_now IS NULL THEN
        RAISE EXCEPTION 'invalid Stage-1 evidence append arguments'
            USING ERRCODE = '22023';
    END IF;

    -- Resolve the verifier principal strictly from PostgreSQL's authenticated session_user.
    SELECT psb.*
      INTO v_binding
      FROM forge_kernel.principal_session_bindings psb
     WHERE psb.db_role = session_user
       AND psb.owner_id = v_owner
       AND psb.active = true
       AND (v_boundary = 'internal' OR psb.visibility_boundary = 'external');
    IF NOT FOUND THEN
        RAISE EXCEPTION 'authenticated database role % is not bound to an active Stage-1 verifier principal',
            session_user
            USING ERRCODE = '42501';
    END IF;

    IF p_claimed_actor IS NOT NULL
       AND p_claimed_actor IS DISTINCT FROM v_binding.principal_id THEN
        RAISE EXCEPTION 'supplied actor_id % does not match authenticated principal % for session role %',
            p_claimed_actor, v_binding.principal_id, session_user
            USING ERRCODE = '42501';
    END IF;

    SELECT o.*
      INTO v_orch
      FROM forge_kernel.orchestrations o
     WHERE o.correlation_id = p_correlation_id
       AND o.owner_id = v_owner
       AND (v_boundary = 'internal' OR o.visibility_boundary = 'external')
       FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'orchestration % is not visible for Stage-1 evidence append', p_correlation_id
            USING ERRCODE = '42501';
    END IF;

    IF v_orch.status IN ('succeeded', 'failed', 'cancelled', 'escalated') THEN
        RAISE EXCEPTION 'orchestration % is already terminal (%)', p_correlation_id, v_orch.status
            USING ERRCODE = '40001';
    END IF;

    -- Verify enrolled active principal and active ci.verify.execute capability grant.
    IF NOT EXISTS (
        SELECT 1
          FROM forge_kernel.principals p
          JOIN forge_kernel.capability_grants g
            ON g.principal_id = p.principal_id
         WHERE p.principal_id = v_binding.principal_id
           AND p.owner_id = v_orch.owner_id
           AND p.active = true
           AND g.owner_id = v_orch.owner_id
           AND g.project_alias = v_orch.project_alias
           AND g.capability = 'ci.verify.execute'
           AND g.revoked_at IS NULL
           AND (g.expires_at IS NULL OR g.expires_at > pg_catalog.clock_timestamp())
           AND (
               v_orch.visibility_boundary = 'internal'
               OR (p.visibility_boundary = 'external' AND g.visibility_boundary = 'external')
           )
    ) THEN
        RAISE EXCEPTION 'authenticated principal % lacks an active ci.verify.execute grant for %',
            v_binding.principal_id, v_orch.project_alias
            USING ERRCODE = '42501';
    END IF;

    -- Verify entitlement against the orchestration's frozen Stage-1 merge policy.
    SELECT fp.*
      INTO v_policy
      FROM forge_kernel.orchestration_stage_policy_bindings binding
      JOIN forge_kernel.frozen_policies fp
        ON fp.policy_digest = binding.policy_digest
       AND fp.policy_kind = binding.policy_scope
     WHERE binding.correlation_id = v_orch.correlation_id
       AND binding.root_policy_digest = v_orch.policy_digest
       AND binding.policy_scope = 'stage1_feature_merge';
    IF NOT FOUND THEN
        RAISE EXCEPTION 'orchestration % has no admitted Stage-1 policy',
            v_orch.correlation_id
            USING ERRCODE = '42501';
    END IF;

    v_rule := v_policy.spec -> p_evidence_rule;
    IF v_policy.spec ->> 'policy_version' IS DISTINCT FROM p_policy_version
       OR v_rule IS NULL
       OR pg_catalog.jsonb_typeof(v_rule) <> 'object'
       OR v_rule ->> 'verifier' IS DISTINCT FROM v_binding.principal_id
       OR v_rule ->> 'suite' IS DISTINCT FROM p_suite
       OR v_rule ->> 'execution_profile' IS DISTINCT FROM p_execution_profile THEN
        RAISE EXCEPTION 'authenticated principal % is not entitled under frozen policy % for %',
            v_binding.principal_id, v_policy.policy_digest, p_evidence_rule
            USING ERRCODE = '42501';
    END IF;

    -- Reject any replayed sub-event or duplicate locator/digest attestation before mutating state.
    IF EXISTS (
        SELECT 1
          FROM forge_kernel.sub_events se
         WHERE se.sub_event_id = p_sub_event_id
    ) OR EXISTS (
        SELECT 1
          FROM forge_kernel.sub_events se
         WHERE se.correlation_id = p_correlation_id
           AND se.idempotency_key = p_idempotency_key
    ) OR EXISTS (
        SELECT 1
          FROM forge_kernel.stage1_evidence_attestations att
         WHERE att.owner_id = v_orch.owner_id
           AND att.project_alias = v_orch.project_alias
           AND att.locator = p_locator
           AND att.artifact_sha256 = p_artifact_sha256
    ) THEN
        RAISE EXCEPTION 'replayed Stage-1 evidence sub-event or attestation'
            USING ERRCODE = '23505';
    END IF;

    IF v_orch.version <> p_expected_version OR v_orch.last_seq <> p_expected_last_seq THEN
        RAISE EXCEPTION 'stale CAS version/seq on orchestration % (expected v%/seq%, actual v%/seq%)',
            p_correlation_id, p_expected_version, p_expected_last_seq, v_orch.version, v_orch.last_seq
            USING ERRCODE = '40001';
    END IF;

    -- Atomic single-transaction writes: artifact -> tx proof -> head CAS -> sub_event -> attestation.
    INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body)
    VALUES (
        p_artifact_sha256,
        p_media_type,
        pg_catalog.octet_length(p_artifact_body),
        p_artifact_body
    )
    ON CONFLICT (sha256) DO NOTHING;

    DELETE FROM forge_kernel.stage1_evidence_tx_proofs
     WHERE ctid IN (
         SELECT ctid
           FROM forge_kernel.stage1_evidence_tx_proofs
          WHERE xact_id < pg_catalog.pg_snapshot_xmin(pg_catalog.pg_current_snapshot())
          LIMIT 32
            FOR UPDATE SKIP LOCKED
     );

    INSERT INTO forge_kernel.stage1_evidence_tx_proofs (
        xact_id,
        owner_id,
        visibility_boundary,
        sub_event_id,
        actor_id,
        authenticated_db_role
    ) VALUES (
        pg_catalog.pg_current_xact_id(),
        v_owner,
        v_boundary,
        p_sub_event_id,
        v_binding.principal_id,
        v_binding.db_role
    );

    UPDATE forge_kernel.orchestrations o
       SET version = o.version + 1,
           last_seq = o.last_seq + 1,
           updated_at = GREATEST(o.updated_at, p_now, pg_catalog.clock_timestamp())
     WHERE o.correlation_id = p_correlation_id
       AND o.version = p_expected_version
       AND o.last_seq = p_expected_last_seq
    RETURNING o.version, o.last_seq
      INTO v_next_version, v_next_seq;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'concurrent CAS conflict on orchestration %', p_correlation_id
            USING ERRCODE = '40001';
    END IF;

    v_payload := pg_catalog.jsonb_build_object(
        'stage', p_stage,
        'locator', p_locator,
        'evidence_rule', p_evidence_rule,
        'suite', p_suite,
        'execution_profile', p_execution_profile,
        'policy_version', p_policy_version,
        'candidate_tree_sha', p_candidate_tree_sha
    );

    INSERT INTO forge_kernel.sub_events (
        correlation_id,
        seq,
        sub_event_id,
        node_role,
        node_kind,
        node_name,
        actor_id,
        idempotency_key,
        causation_ids,
        artifact_sha256,
        payload,
        created_at
    ) VALUES (
        p_correlation_id,
        v_next_seq,
        p_sub_event_id,
        'stage',
        'stage1.evidence',
        p_node_name,
        v_binding.principal_id,
        p_idempotency_key,
        COALESCE(p_causation_ids, '{}'::uuid[]),
        p_artifact_sha256,
        v_payload,
        p_now
    );

    INSERT INTO forge_kernel.stage1_evidence_attestations (
        sub_event_id,
        correlation_id,
        seq,
        owner_id,
        project_alias,
        visibility_boundary,
        locator,
        artifact_sha256,
        policy_digest,
        policy_version,
        evidence_rule,
        suite,
        execution_profile,
        candidate_tree_sha,
        authenticated_db_role,
        authenticated_principal,
        recorded_at
    ) VALUES (
        p_sub_event_id,
        p_correlation_id,
        v_next_seq,
        v_orch.owner_id,
        v_orch.project_alias,
        v_orch.visibility_boundary,
        p_locator,
        p_artifact_sha256,
        v_policy.policy_digest,
        p_policy_version,
        p_evidence_rule,
        p_suite,
        p_execution_profile,
        p_candidate_tree_sha,
        v_binding.db_role,
        v_binding.principal_id,
        p_now
    );

    RETURN QUERY
    SELECT v_next_version,
           v_next_seq,
           v_binding.principal_id,
           v_binding.db_role,
           v_policy.policy_digest;
END;
$fn$;

CREATE OR REPLACE FUNCTION forge_kernel.resolve_stage1_evidence(
    p_owner_id           text,
    p_project_alias      text,
    p_work_item_id       uuid,
    p_owner_agent        text,
    p_candidate_tree_sha text,
    p_locator            text,
    p_artifact_sha256    text
)
 RETURNS TABLE (
     authenticated_verifier text,
     authenticated_db_role  text,
     policy_digest          text,
     policy_version         text,
     evidence_rule          text,
     suite                  text,
     execution_profile      text,
     sub_event_id           uuid,
     correlation_id         uuid,
     body                   bytea
 )
 LANGUAGE sql
 STABLE
 SECURITY INVOKER
 SET search_path = pg_catalog, pg_temp
AS $fn$
    SELECT att.authenticated_principal AS authenticated_verifier,
           att.authenticated_db_role   AS authenticated_db_role,
           att.policy_digest           AS policy_digest,
           att.policy_version          AS policy_version,
           att.evidence_rule           AS evidence_rule,
           att.suite                   AS suite,
           att.execution_profile       AS execution_profile,
           att.sub_event_id            AS sub_event_id,
           att.correlation_id          AS correlation_id,
           a.body                      AS body
      FROM forge_kernel.stage1_evidence_attestations att
      JOIN forge_kernel.work_items wi
        ON wi.work_item_id = p_work_item_id
       AND wi.owner_id = att.owner_id
       AND wi.project_alias = att.project_alias
       AND wi.owner_agent = p_owner_agent
       AND wi.candidate_tree_sha = att.candidate_tree_sha
       AND wi.correlation_id = att.correlation_id
      JOIN forge_kernel.sub_events se
        ON se.sub_event_id = att.sub_event_id
       AND se.correlation_id = att.correlation_id
       AND se.seq = att.seq
       AND se.node_kind = 'stage1.evidence'
       AND se.actor_id = att.authenticated_principal
       AND se.artifact_sha256 = att.artifact_sha256
      JOIN forge_kernel.orchestrations o
        ON o.correlation_id = att.correlation_id
       AND o.owner_id = att.owner_id
       AND o.project_alias = att.project_alias
       AND o.policy_digest = wi.policy_digest
      JOIN forge_kernel.orchestration_stage_policy_bindings binding
        ON binding.correlation_id = o.correlation_id
       AND binding.root_policy_digest = o.policy_digest
       AND binding.policy_scope = 'stage1_feature_merge'
       AND binding.policy_digest = att.policy_digest
      JOIN forge_kernel.frozen_policies fp
        ON fp.policy_digest = binding.policy_digest
       AND fp.policy_kind = binding.policy_scope
      JOIN forge_kernel.principal_session_bindings psb
        ON psb.db_role = att.authenticated_db_role
       AND psb.principal_id = att.authenticated_principal
       AND psb.owner_id = att.owner_id
       AND psb.active = true
      JOIN forge_kernel.principals p
        ON p.principal_id = att.authenticated_principal
       AND p.owner_id = att.owner_id
       AND p.active = true
      JOIN forge_kernel.capability_grants g
        ON g.principal_id = p.principal_id
       AND g.owner_id = att.owner_id
       AND g.project_alias = att.project_alias
       AND g.capability = 'ci.verify.execute'
       AND g.revoked_at IS NULL
       AND (g.expires_at IS NULL OR g.expires_at > pg_catalog.clock_timestamp())
       AND (
           o.visibility_boundary = 'internal'
           OR (p.visibility_boundary = 'external' AND g.visibility_boundary = 'external')
       )
      JOIN forge_kernel.artifacts a
        ON a.sha256 = att.artifact_sha256
     WHERE att.owner_id = p_owner_id
       AND att.project_alias = p_project_alias
       AND att.candidate_tree_sha = p_candidate_tree_sha
       AND att.locator = p_locator
       AND att.artifact_sha256 = p_artifact_sha256
       AND fp.spec ->> 'policy_version' = att.policy_version
       AND fp.spec -> att.evidence_rule ->> 'verifier' = att.authenticated_principal
       AND fp.spec -> att.evidence_rule ->> 'suite' = att.suite
       AND fp.spec -> att.evidence_rule ->> 'execution_profile' = att.execution_profile
       AND pg_catalog.encode(pg_catalog.sha256(a.body), 'hex') = att.artifact_sha256
     LIMIT 1;
$fn$;

CREATE OR REPLACE FUNCTION forge_kernel.resolve_stage1_evidence_for_orchestration(
    p_owner_id           text,
    p_project_alias      text,
    p_correlation_id     uuid,
    p_candidate_tree_sha text,
    p_locator            text,
    p_artifact_sha256    text
)
 RETURNS TABLE (
     authenticated_verifier text,
     authenticated_db_role  text,
     policy_digest          text,
     policy_version         text,
     evidence_rule          text,
     suite                  text,
     execution_profile      text,
     sub_event_id           uuid,
     correlation_id         uuid,
     body                   bytea
 )
 LANGUAGE sql
 STABLE
 SECURITY INVOKER
 SET search_path = pg_catalog, pg_temp
AS $fn$
    SELECT att.authenticated_principal AS authenticated_verifier,
           att.authenticated_db_role   AS authenticated_db_role,
           att.policy_digest           AS policy_digest,
           att.policy_version          AS policy_version,
           att.evidence_rule           AS evidence_rule,
           att.suite                   AS suite,
           att.execution_profile       AS execution_profile,
           att.sub_event_id            AS sub_event_id,
           att.correlation_id          AS correlation_id,
           a.body                      AS body
      FROM forge_kernel.stage1_evidence_attestations att
      JOIN forge_kernel.sub_events se
        ON se.sub_event_id = att.sub_event_id
       AND se.correlation_id = att.correlation_id
       AND se.seq = att.seq
       AND se.node_kind = 'stage1.evidence'
       AND se.actor_id = att.authenticated_principal
       AND se.artifact_sha256 = att.artifact_sha256
      JOIN forge_kernel.orchestrations o
        ON o.correlation_id = att.correlation_id
       AND o.owner_id = att.owner_id
       AND o.project_alias = att.project_alias
      JOIN forge_kernel.orchestration_stage_policy_bindings binding
        ON binding.correlation_id = o.correlation_id
       AND binding.root_policy_digest = o.policy_digest
       AND binding.policy_scope = 'stage1_feature_merge'
       AND binding.policy_digest = att.policy_digest
      JOIN forge_kernel.frozen_policies fp
        ON fp.policy_digest = binding.policy_digest
       AND fp.policy_kind = binding.policy_scope
      JOIN forge_kernel.principal_session_bindings psb
        ON psb.db_role = att.authenticated_db_role
       AND psb.principal_id = att.authenticated_principal
       AND psb.owner_id = att.owner_id
       AND psb.active = true
      JOIN forge_kernel.principals p
        ON p.principal_id = att.authenticated_principal
       AND p.owner_id = att.owner_id
       AND p.active = true
      JOIN forge_kernel.capability_grants g
        ON g.principal_id = p.principal_id
       AND g.owner_id = att.owner_id
       AND g.project_alias = att.project_alias
       AND g.capability = 'ci.verify.execute'
       AND g.revoked_at IS NULL
       AND (g.expires_at IS NULL OR g.expires_at > pg_catalog.clock_timestamp())
       AND (
           o.visibility_boundary = 'internal'
           OR (p.visibility_boundary = 'external' AND g.visibility_boundary = 'external')
       )
      JOIN forge_kernel.artifacts a
        ON a.sha256 = att.artifact_sha256
     WHERE att.owner_id = p_owner_id
       AND att.project_alias = p_project_alias
       AND att.correlation_id = p_correlation_id
       AND att.candidate_tree_sha = p_candidate_tree_sha
       AND att.locator = p_locator
       AND att.artifact_sha256 = p_artifact_sha256
       AND fp.spec ->> 'policy_version' = att.policy_version
       AND fp.spec -> att.evidence_rule ->> 'verifier' = att.authenticated_principal
       AND fp.spec -> att.evidence_rule ->> 'suite' = att.suite
       AND fp.spec -> att.evidence_rule ->> 'execution_profile' = att.execution_profile
       AND pg_catalog.encode(pg_catalog.sha256(a.body), 'hex') = att.artifact_sha256
     LIMIT 1;
$fn$;
