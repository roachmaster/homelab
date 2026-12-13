-- Migration 0092: Authenticated Stage-1 Evidence Authority (`forge_kernel`, additive).
--
-- Closes the Q13c blocker defect:
--   Migration 0083 grants runtime roles INSERT on `forge_kernel.sub_events` with
--   an unauthenticated free-text `actor_id`, and migration 0086 checks only
--   artifact-digest possession/visibility. Neither binds Stage-1 evidence
--   provenance to the PostgreSQL session's authenticated login role
--   (`session_user`) or to the kernel's frozen Stage-1 merge policy.
--
-- Enforcement mechanism:
--   1. `forge_kernel.principal_session_bindings`: owner-managed 1:1 bijection
--      from an exclusive, dedicated PostgreSQL login role (`db_role`) to an
--      enrolled `forge_kernel.principals(principal_id)`. Shared multi-tenant
--      runtime roles (`forge_agent`, `forge_coding_worker`,
--      `forge_coding_reconciler`, `forge_gpu_worker`, `forge_pg_proxy`,
--      `forge_event_relay`, `forge_workspace_supervisor`, `muse_proxy_writer`,
--      plus optional readers and superuser/owner roles) are structurally
--      excluded by CHECK constraint. Zero runtime write privileges.
--   2. `forge_kernel.stage1_evidence_tx_proofs`: private transaction-scoped
--      proof ledger (owned by `forge_agent_owner`, ENABLE+FORCE RLS, zero
--      PUBLIC or runtime privileges) written exclusively inside
--      `forge_kernel.append_stage1_evidence(...)`.
--   3. `forge_kernel.stage1_evidence_attestations`: strictly append-only
--      attestation ledger (ENABLE+FORCE RLS, BEFORE UPDATE/DELETE/TRUNCATE
--      guard, zero runtime write privileges) written atomically with the
--      artifact, CAS head advance, and `stage1.evidence` sub-event inside
--      `forge_kernel.append_stage1_evidence(...)`.
--   4. RESTRICTIVE INSERT RLS policy `sub_events_stage1_evidence_authority` and
--      BEFORE INSERT trigger `sub_events_stage1_evidence_authority_guard` on
--      `forge_kernel.sub_events`:
--        - blocks any direct `INSERT` with `node_kind = 'stage1.evidence'`
--          outside `forge_kernel.append_stage1_evidence(...)`, and
--        - blocks any runtime session from forging an `actor_id` that is
--          actively bound in `principal_session_bindings` to another DB role.
--   5. `forge_kernel.append_stage1_evidence(...)` (`SECURITY DEFINER`, owned by
--      `forge_agent_owner`): resolves the verifier principal strictly from
--      `session_user` via `principal_session_bindings`, rejects any mismatched
--      `p_claimed_actor`, verifies active principal + `ci.verify.execute` grant
--      + entitlement against `forge_kernel.frozen_policies`
--      (`policy_kind = 'stage1_feature_merge'`), rejects replayed sub-events /
--      attestations and stale CAS with zero partial state, and atomically
--      commits artifact + head CAS + `sub_events` + attestation.
--   6. `forge_kernel.resolve_stage1_evidence(...)` and
--      `forge_kernel.resolve_stage1_evidence_for_orchestration(...)`
--      (`STABLE SECURITY INVOKER`): guardian-side resolver queries verifying
--      the attestation, `stage1.evidence` sub-event, active session binding,
--      active principal + `ci.verify.execute` grant, content-addressed artifact
--      digest, and exact frozen policy entitlement.
--
-- Additive migration only: migrations 0001..0091 remain byte-immutable.

SET LOCAL ROLE forge_agent_owner;

-- 1. Exclusive 1:1 authenticated DB-session-role to kernel-principal bindings.
CREATE TABLE forge_kernel.principal_session_bindings (
    db_role             text PRIMARY KEY
                        CONSTRAINT principal_session_bindings_db_role_check
                        CHECK (
                            db_role ~ '^[a-z_][a-z0-9_-]{0,62}$'
                            AND db_role NOT IN (
                                'forge_agent_owner',
                                'forge_agent',
                                'forge_coding_worker',
                                'forge_coding_reconciler',
                                'forge_gpu_worker',
                                'forge_pg_proxy',
                                'forge_event_relay',
                                'forge_workspace_supervisor',
                                'muse_proxy_writer',
                                'muse_events',
                                'homelab_mcp',
                                'public',
                                'postgres'
                            )
                        ),
    principal_id        text NOT NULL UNIQUE
                        CONSTRAINT principal_session_bindings_principal_fkey
                        REFERENCES forge_kernel.principals (principal_id),
    owner_id            text NOT NULL
                        CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(owner_id) <> ''),
    visibility_boundary text NOT NULL DEFAULT 'internal'
                        CHECK (visibility_boundary IN ('internal', 'external')),
    active              boolean NOT NULL DEFAULT true,
    created_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    updated_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);

ALTER TABLE forge_kernel.principal_session_bindings OWNER TO forge_agent_owner;

CREATE INDEX principal_session_bindings_owner_principal_idx
    ON forge_kernel.principal_session_bindings (owner_id, principal_id)
    WHERE active = true;

-- 2. Private transaction-scoped proof ledger for append_stage1_evidence -> sub_events.
CREATE TABLE forge_kernel.stage1_evidence_tx_proofs (
    xact_id               xid8 NOT NULL,
    owner_id              text NOT NULL
                          CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                             AND pg_catalog.btrim(owner_id) <> ''),
    visibility_boundary   text NOT NULL
                          CHECK (visibility_boundary IN ('internal', 'external')),
    sub_event_id          uuid NOT NULL,
    actor_id              text NOT NULL
                          CHECK (pg_catalog.octet_length(actor_id) BETWEEN 1 AND 128
                             AND pg_catalog.btrim(actor_id) <> ''),
    authenticated_db_role text NOT NULL
                          CHECK (authenticated_db_role ~ '^[a-z_][a-z0-9_-]{0,62}$'),
    PRIMARY KEY (xact_id, owner_id, visibility_boundary, sub_event_id)
);

ALTER TABLE forge_kernel.stage1_evidence_tx_proofs OWNER TO forge_agent_owner;

-- 3. Strictly append-only authenticated Stage-1 evidence attestation ledger.
CREATE TABLE forge_kernel.stage1_evidence_attestations (
    sub_event_id            uuid PRIMARY KEY
                            CONSTRAINT stage1_evidence_attestations_sub_event_id_fkey
                            REFERENCES forge_kernel.sub_events (sub_event_id),
    correlation_id          uuid NOT NULL,
    seq                     bigint NOT NULL
                            CONSTRAINT stage1_evidence_attestations_seq_check
                            CHECK (seq >= 2),
    owner_id                text NOT NULL
                            CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(owner_id) <> ''),
    project_alias           text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary     text NOT NULL DEFAULT 'internal'
                            CHECK (visibility_boundary IN ('internal', 'external')),
    locator                 text NOT NULL
                            CONSTRAINT stage1_evidence_attestations_locator_check
                            CHECK (pg_catalog.octet_length(locator) BETWEEN 1 AND 512
                               AND locator ~ '^[!-~]+$'),
    artifact_sha256         text NOT NULL
                            CONSTRAINT stage1_evidence_attestations_artifact_fkey
                            REFERENCES forge_kernel.artifacts (sha256),
    policy_digest           text NOT NULL
                            CONSTRAINT stage1_evidence_attestations_policy_fkey
                            REFERENCES forge_kernel.frozen_policies (policy_digest),
    policy_version          text NOT NULL
                            CHECK (pg_catalog.octet_length(policy_version) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(policy_version) <> ''),
    evidence_rule           text NOT NULL
                            CONSTRAINT stage1_evidence_attestations_rule_check
                            CHECK (evidence_rule IN ('unit_test_run', 'component_test_report')),
    suite                   text NOT NULL
                            CHECK (pg_catalog.octet_length(suite) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(suite) <> ''),
    execution_profile       text NOT NULL
                            CHECK (pg_catalog.octet_length(execution_profile) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(execution_profile) <> ''),
    candidate_tree_sha      text NOT NULL
                            CONSTRAINT stage1_evidence_attestations_tree_sha_check
                            CHECK (candidate_tree_sha ~ '^[0-9a-f]{40}$'),
    authenticated_db_role   text NOT NULL
                            CONSTRAINT stage1_evidence_attestations_db_role_fkey
                            REFERENCES forge_kernel.principal_session_bindings (db_role),
    authenticated_principal text NOT NULL
                            CONSTRAINT stage1_evidence_attestations_principal_fkey
                            REFERENCES forge_kernel.principals (principal_id),
    recorded_at             timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    CONSTRAINT stage1_evidence_attestations_sub_event_fkey
        FOREIGN KEY (correlation_id, seq)
        REFERENCES forge_kernel.sub_events (correlation_id, seq),
    CONSTRAINT stage1_evidence_attestations_locator_sha_uidx
        UNIQUE (owner_id, project_alias, locator, artifact_sha256)
);

ALTER TABLE forge_kernel.stage1_evidence_attestations OWNER TO forge_agent_owner;

CREATE INDEX stage1_evidence_attestations_resolve_idx
    ON forge_kernel.stage1_evidence_attestations (
        owner_id,
        project_alias,
        candidate_tree_sha,
        locator,
        artifact_sha256
    );

CREATE INDEX stage1_evidence_attestations_corr_idx
    ON forge_kernel.stage1_evidence_attestations (correlation_id, seq);

CREATE FUNCTION forge_kernel._reject_stage1_evidence_attestations_mutation()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    RAISE EXCEPTION 'forge_kernel.stage1_evidence_attestations is append-only; % is forbidden', TG_OP
        USING ERRCODE = '42501';
END;
$fn$;

ALTER FUNCTION forge_kernel._reject_stage1_evidence_attestations_mutation()
    OWNER TO forge_agent_owner;

CREATE TRIGGER stage1_evidence_attestations_append_only_guard
    BEFORE UPDATE OR DELETE OR TRUNCATE ON forge_kernel.stage1_evidence_attestations
    FOR EACH STATEMENT
    EXECUTE FUNCTION forge_kernel._reject_stage1_evidence_attestations_mutation();

-- 4. Enable and FORCE Row-Level Security with owner + visibility_boundary isolation
--    on every new M0092 table.
ALTER TABLE forge_kernel.principal_session_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.principal_session_bindings FORCE ROW LEVEL SECURITY;

CREATE POLICY principal_session_bindings_boundary_isolation
    ON forge_kernel.principal_session_bindings
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    );

ALTER TABLE forge_kernel.stage1_evidence_tx_proofs ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.stage1_evidence_tx_proofs FORCE ROW LEVEL SECURITY;

CREATE POLICY stage1_evidence_tx_proofs_boundary_isolation
    ON forge_kernel.stage1_evidence_tx_proofs
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    );

ALTER TABLE forge_kernel.stage1_evidence_attestations ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.stage1_evidence_attestations FORCE ROW LEVEL SECURITY;

CREATE POLICY stage1_evidence_attestations_boundary_isolation
    ON forge_kernel.stage1_evidence_attestations
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    );

-- 5. SECURITY DEFINER predicates + direct-SQL sub_events bypass guards.
CREATE FUNCTION forge_kernel._sub_event_stage1_authorized(
    p_sub_event_id uuid,
    p_actor_id     text
)
 RETURNS boolean
 LANGUAGE plpgsql
 VOLATILE
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_owner    text;
    v_boundary text;
    v_xid      xid8;
BEGIN
    v_owner := pg_catalog.current_setting('forge.kernel_owner', true);
    v_boundary := pg_catalog.current_setting('forge.kernel_boundary', true);
    IF v_owner IS NULL
       OR pg_catalog.btrim(v_owner) = ''
       OR v_boundary NOT IN ('internal', 'external') THEN
        RETURN false;
    END IF;

    v_xid := pg_catalog.pg_current_xact_id_if_assigned();
    IF v_xid IS NULL THEN
        RETURN false;
    END IF;

    RETURN EXISTS (
        SELECT 1
          FROM forge_kernel.stage1_evidence_tx_proofs p
         WHERE p.xact_id = v_xid
           AND p.owner_id = v_owner
           AND p.visibility_boundary = v_boundary
           AND p.sub_event_id = p_sub_event_id
           AND p.actor_id = p_actor_id
           AND p.authenticated_db_role = session_user
    );
END;
$fn$;

ALTER FUNCTION forge_kernel._sub_event_stage1_authorized(uuid, text)
    OWNER TO forge_agent_owner;

CREATE FUNCTION forge_kernel._sub_event_actor_session_allowed(p_actor_id text)
 RETURNS boolean
 LANGUAGE plpgsql
 STABLE
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_owner      text;
    v_boundary   text;
    v_bound_role text;
BEGIN
    v_owner := pg_catalog.current_setting('forge.kernel_owner', true);
    v_boundary := pg_catalog.current_setting('forge.kernel_boundary', true);
    IF v_owner IS NULL
       OR pg_catalog.btrim(v_owner) = ''
       OR v_boundary NOT IN ('internal', 'external') THEN
        RETURN false;
    END IF;

    SELECT psb.db_role
      INTO v_bound_role
      FROM forge_kernel.principal_session_bindings psb
     WHERE psb.principal_id = p_actor_id
       AND psb.active = true
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN true;
    END IF;

    RETURN session_user = v_bound_role;
END;
$fn$;

ALTER FUNCTION forge_kernel._sub_event_actor_session_allowed(text)
    OWNER TO forge_agent_owner;

CREATE FUNCTION forge_kernel._enforce_sub_event_stage1_authority()
 RETURNS trigger
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_owner    text;
    v_boundary text;
BEGIN
    IF NEW.node_kind = 'stage1.evidence' THEN
        IF NOT forge_kernel._sub_event_stage1_authorized(NEW.sub_event_id, NEW.actor_id) THEN
            RAISE EXCEPTION 'stage1.evidence sub-events require forge_kernel.append_stage1_evidence()'
                USING ERRCODE = '42501';
        END IF;
        RETURN NEW;
    END IF;

    v_owner := pg_catalog.current_setting('forge.kernel_owner', true);
    v_boundary := pg_catalog.current_setting('forge.kernel_boundary', true);
    IF v_owner IS NOT NULL
       AND pg_catalog.btrim(v_owner) <> ''
       AND v_boundary IN ('internal', 'external') THEN
        IF NOT forge_kernel._sub_event_actor_session_allowed(NEW.actor_id) THEN
            RAISE EXCEPTION 'actor_id % is exclusively bound to another authenticated session role', NEW.actor_id
                USING ERRCODE = '42501';
        END IF;
    END IF;

    RETURN NEW;
END;
$fn$;

ALTER FUNCTION forge_kernel._enforce_sub_event_stage1_authority()
    OWNER TO forge_agent_owner;

DROP TRIGGER IF EXISTS sub_events_stage1_evidence_authority_guard ON forge_kernel.sub_events;
CREATE TRIGGER sub_events_stage1_evidence_authority_guard
    BEFORE INSERT ON forge_kernel.sub_events
    FOR EACH ROW
    EXECUTE FUNCTION forge_kernel._enforce_sub_event_stage1_authority();

DROP POLICY IF EXISTS sub_events_stage1_evidence_authority ON forge_kernel.sub_events;
CREATE POLICY sub_events_stage1_evidence_authority ON forge_kernel.sub_events
    AS RESTRICTIVE
    FOR INSERT
    WITH CHECK (
        forge_kernel._sub_event_actor_session_allowed(actor_id)
        AND (
            node_kind <> 'stage1.evidence'
            OR forge_kernel._sub_event_stage1_authorized(sub_event_id, actor_id)
        )
    );

-- 6. Authenticated Stage-1 evidence append SQL API (atomic, fail-closed, non-replayable).
CREATE FUNCTION forge_kernel.append_stage1_evidence(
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

    IF v_orch.policy_digest IS NULL THEN
        RAISE EXCEPTION 'orchestration % has no frozen policy_digest for Stage-1 evidence', p_correlation_id
            USING ERRCODE = '42501';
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
      FROM forge_kernel.frozen_policies fp
     WHERE fp.policy_digest = v_orch.policy_digest
       AND fp.policy_kind = 'stage1_feature_merge';
    IF NOT FOUND THEN
        RAISE EXCEPTION 'frozen policy % is missing or not a stage1_feature_merge policy',
            v_orch.policy_digest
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
            v_binding.principal_id, v_orch.policy_digest, p_evidence_rule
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
        v_orch.policy_digest,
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
           v_orch.policy_digest;
END;
$fn$;

ALTER FUNCTION forge_kernel.append_stage1_evidence(
    uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
) OWNER TO forge_agent_owner;

-- 7. Guardian-side resolvers verifying authenticated provenance against frozen_policies.
CREATE FUNCTION forge_kernel.resolve_stage1_evidence(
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
       AND wi.policy_digest = att.policy_digest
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
       AND o.policy_digest = att.policy_digest
      JOIN forge_kernel.frozen_policies fp
        ON fp.policy_digest = o.policy_digest
       AND fp.policy_kind = 'stage1_feature_merge'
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

ALTER FUNCTION forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text)
    OWNER TO forge_agent_owner;

CREATE FUNCTION forge_kernel.resolve_stage1_evidence_for_orchestration(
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
       AND o.policy_digest = att.policy_digest
      JOIN forge_kernel.frozen_policies fp
        ON fp.policy_digest = o.policy_digest
       AND fp.policy_kind = 'stage1_feature_merge'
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

ALTER FUNCTION forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text)
    OWNER TO forge_agent_owner;

-- 8. Least-privilege ACLs: REVOKE ALL from PUBLIC and optional readers, zero write grants
--    to runtime roles, zero append_stage1_evidence EXECUTE for shared runtime roles.
REVOKE ALL ON TABLE
    forge_kernel.principal_session_bindings,
    forge_kernel.stage1_evidence_tx_proofs,
    forge_kernel.stage1_evidence_attestations
FROM PUBLIC;

REVOKE ALL ON FUNCTION
    forge_kernel._reject_stage1_evidence_attestations_mutation(),
    forge_kernel._sub_event_stage1_authorized(uuid, text),
    forge_kernel._sub_event_actor_session_allowed(text),
    forge_kernel._enforce_sub_event_stage1_authority(),
    forge_kernel.append_stage1_evidence(
        uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
    ),
    forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text),
    forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text)
FROM PUBLIC;

DO $acl$
DECLARE
    reader_role text;
BEGIN
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = reader_role) THEN
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON TABLE
                    forge_kernel.principal_session_bindings,
                    forge_kernel.stage1_evidence_tx_proofs,
                    forge_kernel.stage1_evidence_attestations
                 FROM %I',
                reader_role
            );
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON FUNCTION
                    forge_kernel._reject_stage1_evidence_attestations_mutation(),
                    forge_kernel._sub_event_stage1_authorized(uuid, text),
                    forge_kernel._sub_event_actor_session_allowed(text),
                    forge_kernel._enforce_sub_event_stage1_authority(),
                    forge_kernel.append_stage1_evidence(
                        uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
                    ),
                    forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text),
                    forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text)
                 FROM %I',
                reader_role
            );
        END IF;
    END LOOP;
END;
$acl$;

-- Read-only SELECT grants for guardian / reconciler / runner / proxy / relay inspection.
GRANT SELECT ON TABLE forge_kernel.principal_session_bindings
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy;

GRANT SELECT ON TABLE forge_kernel.stage1_evidence_attestations
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy, forge_event_relay;

-- RLS helper predicates required for existing runtime writers on forge_kernel.sub_events.
GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_stage1_authorized(uuid, text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_workspace_supervisor;

GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_actor_session_allowed(text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_workspace_supervisor;

-- Guardian-side read-only resolver grants (SECURITY INVOKER; respects RLS).
GRANT EXECUTE ON FUNCTION forge_kernel.resolve_stage1_evidence(text, text, uuid, text, text, text, text)
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy;

GRANT EXECUTE ON FUNCTION forge_kernel.resolve_stage1_evidence_for_orchestration(text, text, uuid, text, text, text)
    TO forge_agent, forge_coding_reconciler, forge_pg_proxy;

-- Dedicated verifier role grant when provisioned on host or test cluster (never shared roles).
DO $verifier_acl$
BEGIN
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'forge_ci_verifier') THEN
        GRANT USAGE ON SCHEMA forge_kernel TO forge_ci_verifier;
        GRANT EXECUTE ON FUNCTION forge_kernel.append_stage1_evidence(
            uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
        ) TO forge_ci_verifier;
    END IF;
END;
$verifier_acl$;
