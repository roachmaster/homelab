-- Migration 0090: Wave-5 SDLC Contracts & FEBOK Kernel Schema (`forge_kernel`, additive).
--
-- Design authority: SDLC_CONTRACTS_AND_FEBOK_SPEC.md (§§2-6) + Leonardo's locked
-- decisions of 2026-12-12 ~23:15 CST (7-state WorkState, terminal closure,
-- append-only stage facts distinct from WorkState, AuthorizationGate waits in
-- transition_block_decisions, DAG dependencies keyed on required_stage_fact,
-- DefectRca + 23-code defect_taxonomy, requirement_contracts &
-- comprehension_manifests, DORA-5 + TOC security_invoker views, M59 ACL guard).
--
-- Additive migration only: migrations 0001..0089 remain byte-immutable.

-- 1. Work items & LOCKED closed 7-state WorkState + terminal closure.
CREATE TABLE forge_kernel.work_items (
    work_item_id        uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    owner_id            text NOT NULL
                        CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(owner_id) <> ''),
    project_alias       text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary text NOT NULL DEFAULT 'internal'
                        CHECK (visibility_boundary IN ('internal', 'external')),
    correlation_id      uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    parent_work_item_id uuid REFERENCES forge_kernel.work_items (work_item_id),
    work_key            text CHECK (work_key IS NULL OR work_key ~ '^[A-Za-z0-9_.:/-]{1,96}$'),
    work_kind           text NOT NULL DEFAULT 'feature'
                        CHECK (work_kind IN ('feature', 'defect', 'chore', 'spike', 'release', 'incident')),
    title               text NOT NULL
                        CHECK (pg_catalog.octet_length(title) BETWEEN 1 AND 512
                           AND pg_catalog.btrim(title) <> ''),
    work_state          text NOT NULL DEFAULT 'queued'
                        CONSTRAINT work_items_work_state_check
                        CHECK (work_state IN (
                            'queued',
                            'in_progress',
                            'stage1_verify',
                            'stage2_main',
                            'stage3_rc',
                            'stage4_qa',
                            'done'
                        )),
    terminal_outcome    text
                        CONSTRAINT work_items_terminal_outcome_check
                        CHECK (terminal_outcome IN ('completed', 'cancelled')),
    candidate_tree_sha  text CHECK (candidate_tree_sha IS NULL OR candidate_tree_sha ~ '^[0-9a-f]{40}$'),
    candidate_commit_oid text CHECK (candidate_commit_oid IS NULL OR candidate_commit_oid ~ '^[0-9a-f]{40}$'),
    owner_agent         text CHECK (owner_agent IS NULL OR owner_agent ~ '^[a-z][a-z0-9_.-]{0,63}$'),
    policy_digest       text REFERENCES forge_kernel.frozen_policies (policy_digest),
    state_entered_at    timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    created_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    updated_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    settled_at          timestamptz,
    metadata            jsonb NOT NULL DEFAULT '{}'::jsonb
                        CHECK (pg_catalog.jsonb_typeof(metadata) = 'object'
                           AND pg_catalog.octet_length(metadata::text) <= 32768),
    UNIQUE (work_item_id, owner_id, project_alias),
    CONSTRAINT work_items_no_self_parent_check
        CHECK (parent_work_item_id IS NULL OR parent_work_item_id <> work_item_id),
    CONSTRAINT work_items_terminal_closure_check
        CHECK ((work_state = 'done') = (terminal_outcome IS NOT NULL AND settled_at IS NOT NULL)),
    CONSTRAINT work_items_terminal_fields_paired_check
        CHECK ((terminal_outcome IS NULL) = (settled_at IS NULL))
);

CREATE INDEX work_items_active_wip_idx
    ON forge_kernel.work_items (owner_id, project_alias, work_state, state_entered_at, work_item_id)
    WHERE work_state <> 'done';

CREATE INDEX work_items_candidate_tree_idx
    ON forge_kernel.work_items (owner_id, project_alias, candidate_tree_sha)
    WHERE candidate_tree_sha IS NOT NULL;

CREATE UNIQUE INDEX work_items_owner_project_key_uidx
    ON forge_kernel.work_items (owner_id, project_alias, work_key)
    WHERE work_key IS NOT NULL;

CREATE INDEX work_items_correlation_idx
    ON forge_kernel.work_items (correlation_id)
    WHERE correlation_id IS NOT NULL;

-- 2. Five append-only stage facts per candidate_tree_sha, kept DISTINCT from work_state (GOV-03).
--    stage4_qa records `deployed` on /owned/latest activation; the work item advances to
--    `done` only on `qa_passed`. Strictly append-only (no UPDATE or DELETE path).
CREATE TABLE forge_kernel.stage_facts (
    fact_id              uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    owner_id             text NOT NULL
                         CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                            AND pg_catalog.btrim(owner_id) <> ''),
    project_alias        text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary  text NOT NULL DEFAULT 'internal'
                         CHECK (visibility_boundary IN ('internal', 'external')),
    candidate_tree_sha   text NOT NULL CHECK (candidate_tree_sha ~ '^[0-9a-f]{40}$'),
    candidate_commit_oid text CHECK (candidate_commit_oid IS NULL OR candidate_commit_oid ~ '^[0-9a-f]{40}$'),
    work_item_id         uuid,
    stage_fact           text NOT NULL
                         CONSTRAINT stage_facts_kind_check
                         CHECK (stage_fact IN (
                             'merged',
                             'main_embedded_passed',
                             'rc_passed',
                             'deployed',
                             'qa_passed'
                         )),
    actor_id             text NOT NULL
                         CHECK (pg_catalog.octet_length(actor_id) BETWEEN 1 AND 128
                            AND pg_catalog.btrim(actor_id) <> ''),
    evidence_ref         text NOT NULL
                         CHECK (pg_catalog.octet_length(evidence_ref) BETWEEN 1 AND 512
                            AND pg_catalog.btrim(evidence_ref) <> ''),
    artifact_sha256      text REFERENCES forge_kernel.artifacts (sha256),
    correlation_id       uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    metadata             jsonb NOT NULL DEFAULT '{}'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(metadata) = 'object'
                            AND pg_catalog.octet_length(metadata::text) <= 32768),
    recorded_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    UNIQUE (owner_id, project_alias, candidate_tree_sha, stage_fact),
    FOREIGN KEY (work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias)
);

CREATE INDEX stage_facts_work_item_idx
    ON forge_kernel.stage_facts (work_item_id, stage_fact, recorded_at)
    WHERE work_item_id IS NOT NULL;

CREATE INDEX stage_facts_fact_recorded_idx
    ON forge_kernel.stage_facts (owner_id, project_alias, stage_fact, recorded_at DESC);

CREATE FUNCTION forge_kernel._reject_stage_facts_mutation()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    RAISE EXCEPTION 'forge_kernel.stage_facts is append-only; % is forbidden', TG_OP
        USING ERRCODE = '42501';
END;
$fn$;

CREATE TRIGGER stage_facts_append_only_guard
    BEFORE UPDATE OR DELETE OR TRUNCATE ON forge_kernel.stage_facts
    FOR EACH STATEMENT
    EXECUTE FUNCTION forge_kernel._reject_stage_facts_mutation();

-- 3. Transition block decisions (AuthorizationGate waits live HERE, never in work_state).
CREATE TABLE forge_kernel.transition_block_decisions (
    decision_id         uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    owner_id            text NOT NULL
                        CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(owner_id) <> ''),
    project_alias       text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary text NOT NULL DEFAULT 'internal'
                        CHECK (visibility_boundary IN ('internal', 'external')),
    work_item_id        uuid NOT NULL,
    correlation_id      uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    transition          text NOT NULL
                        CHECK (pg_catalog.octet_length(transition) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(transition) <> ''),
    from_state          text CHECK (from_state IS NULL OR from_state IN (
                            'queued', 'in_progress', 'stage1_verify', 'stage2_main',
                            'stage3_rc', 'stage4_qa', 'done'
                        )),
    to_state            text CHECK (to_state IS NULL OR to_state IN (
                            'queued', 'in_progress', 'stage1_verify', 'stage2_main',
                            'stage3_rc', 'stage4_qa', 'done'
                        )),
    block_kind          text NOT NULL
                        CONSTRAINT transition_block_decisions_block_kind_check
                        CHECK (block_kind IN (
                            'unmet_dependency',
                            'stage_failure',
                            'authorization_gate'
                        )),
    rule_id             text NOT NULL CHECK (rule_id ~ '^[A-Za-z0-9_.:/-]{1,128}$'),
    policy_version      text NOT NULL
                        CHECK (pg_catalog.octet_length(policy_version) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(policy_version) <> ''),
    evidence_ref        text CHECK (evidence_ref IS NULL OR (
                            pg_catalog.octet_length(evidence_ref) BETWEEN 1 AND 512
                            AND pg_catalog.btrim(evidence_ref) <> ''
                        )),
    resolution          text CHECK (resolution IS NULL OR (
                            pg_catalog.octet_length(resolution) BETWEEN 1 AND 2048
                            AND pg_catalog.btrim(resolution) <> ''
                        )),
    blocked_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    resolved_at         timestamptz,
    resolved_by         text CHECK (resolved_by IS NULL OR (
                            pg_catalog.octet_length(resolved_by) BETWEEN 1 AND 128
                            AND pg_catalog.btrim(resolved_by) <> ''
                        )),
    metadata            jsonb NOT NULL DEFAULT '{}'::jsonb
                        CHECK (pg_catalog.jsonb_typeof(metadata) = 'object'
                           AND pg_catalog.octet_length(metadata::text) <= 32768),
    FOREIGN KEY (work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias),
    CONSTRAINT transition_block_decisions_interval_check
        CHECK (resolved_at IS NULL OR resolved_at >= blocked_at)
);

CREATE INDEX transition_block_decisions_open_idx
    ON forge_kernel.transition_block_decisions (owner_id, project_alias, block_kind, work_item_id, blocked_at)
    WHERE resolved_at IS NULL;

CREATE INDEX transition_block_decisions_auth_gate_idx
    ON forge_kernel.transition_block_decisions (owner_id, project_alias, blocked_at, resolved_at)
    WHERE block_kind = 'authorization_gate';

CREATE INDEX transition_block_decisions_work_item_idx
    ON forge_kernel.transition_block_decisions (work_item_id, blocked_at DESC);

-- 4. Work dependencies DAG edges whose satisfaction keys on required_stage_fact
--    (default 'merged'), NEVER on work_state = 'done' (spec SS3.1 #3).
CREATE TABLE forge_kernel.work_dependencies (
    owner_id                text NOT NULL
                            CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(owner_id) <> ''),
    project_alias           text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary     text NOT NULL DEFAULT 'internal'
                            CHECK (visibility_boundary IN ('internal', 'external')),
    work_item_id            uuid NOT NULL,
    depends_on_work_item_id uuid NOT NULL,
    required_stage_fact     text NOT NULL DEFAULT 'merged'
                            CONSTRAINT work_dependencies_required_stage_fact_check
                            CHECK (required_stage_fact IN (
                                'merged',
                                'main_embedded_passed',
                                'rc_passed',
                                'deployed',
                                'qa_passed'
                            )),
    created_at              timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    PRIMARY KEY (work_item_id, depends_on_work_item_id),
    FOREIGN KEY (work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias),
    FOREIGN KEY (depends_on_work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias),
    CONSTRAINT work_dependencies_no_self_edge_check
        CHECK (work_item_id <> depends_on_work_item_id)
);

CREATE INDEX work_dependencies_upstream_idx
    ON forge_kernel.work_dependencies (depends_on_work_item_id, work_item_id);

CREATE INDEX work_dependencies_scope_idx
    ON forge_kernel.work_dependencies (owner_id, project_alias, required_stage_fact);

CREATE FUNCTION forge_kernel._reject_work_dependency_cycle()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    IF NEW.work_item_id = NEW.depends_on_work_item_id THEN
        RAISE EXCEPTION 'work_dependencies self-cycle forbidden'
            USING ERRCODE = '23514';
    END IF;

    IF EXISTS (
        WITH RECURSIVE walk(node_id, visited) AS (
            SELECT d.depends_on_work_item_id,
                   ARRAY[d.depends_on_work_item_id]
              FROM forge_kernel.work_dependencies d
             WHERE d.work_item_id = NEW.depends_on_work_item_id
               AND d.owner_id = NEW.owner_id
               AND d.project_alias = NEW.project_alias
            UNION ALL
            SELECT d.depends_on_work_item_id,
                   w.visited || d.depends_on_work_item_id
              FROM walk w
              JOIN forge_kernel.work_dependencies d
                ON d.work_item_id = w.node_id
               AND d.owner_id = NEW.owner_id
               AND d.project_alias = NEW.project_alias
             WHERE w.node_id <> NEW.work_item_id
               AND NOT (d.depends_on_work_item_id = ANY(w.visited))
        )
        SELECT 1
          FROM walk
         WHERE node_id = NEW.work_item_id
    ) THEN
        RAISE EXCEPTION 'work_dependencies cycle detected for work_item_id % -> %',
            NEW.work_item_id, NEW.depends_on_work_item_id
            USING ERRCODE = '23514';
    END IF;

    RETURN NEW;
END;
$fn$;

CREATE TRIGGER work_dependencies_dag_acyclic_guard
    BEFORE INSERT OR UPDATE ON forge_kernel.work_dependencies
    FOR EACH ROW
    EXECUTE FUNCTION forge_kernel._reject_work_dependency_cycle();

-- 5. FEBOK defect taxonomy (seeded with the exact 23 codes from spec SS5.1) + DefectRca storage (spec SS4.6).
CREATE TABLE forge_kernel.defect_taxonomy (
    code        text PRIMARY KEY CHECK (code ~ '^[A-Z]{3}-[0-9]{2}$'),
    category    text NOT NULL CHECK (category IN ('REQ', 'CMP', 'PLN', 'IMP', 'TST', 'INT', 'CFG', 'ENV', 'GOV')),
    label       text NOT NULL
                CHECK (pg_catalog.octet_length(label) BETWEEN 1 AND 128
                   AND pg_catalog.btrim(label) <> ''),
    description text NOT NULL
                CHECK (pg_catalog.octet_length(description) BETWEEN 1 AND 512
                   AND pg_catalog.btrim(description) <> ''),
    created_at  timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);

INSERT INTO forge_kernel.defect_taxonomy (code, category, label, description)
VALUES
    ('REQ-01', 'REQ', 'Ambiguous requirement',           'Ambiguous or underspecified requirement contract'),
    ('REQ-02', 'REQ', 'Missing invariant or criterion',  'Missing precondition, invariant, limit, or acceptance criterion'),
    ('REQ-03', 'REQ', 'Contradictory requirement',       'Contradictory or unaligned requirement scope across contracts'),
    ('REQ-04', 'REQ', 'Missing failure behavior',        'Uncaptured failure, recovery, or boundary behavior in requirements'),
    ('REQ-05', 'REQ', 'Requirement drift',               'Requirement drift or unrecorded contract change'),
    ('CMP-01', 'CMP', 'Incomplete comprehension',        'Incomplete codebase, schema, or dependency comprehension'),
    ('CMP-02', 'CMP', 'Misread contract or invariant',   'Misread existing contract, schema constraint, or system invariant'),
    ('CMP-03', 'CMP', 'Unverified assumption',           'Unverified assumption left open in comprehension manifest'),
    ('PLN-01', 'PLN', 'Incomplete plan decomposition',   'Incomplete slice decomposition or missing dependency edge'),
    ('PLN-02', 'PLN', 'Unplanned rollout conflict',      'Unplanned migration ordering, rollout sequence, or fence conflict'),
    ('IMP-01', 'IMP', 'Implementation logic defect',     'Logic, computation, or state-transition implementation defect'),
    ('IMP-02', 'IMP', 'Boundary or contract violation',  'Typed contract, encapsulation boundary, or schema invariant violation'),
    ('IMP-03', 'IMP', 'Incomplete resilience handling',  'Incomplete error handling, cancellation, cleanup, or idempotency'),
    ('TST-01', 'TST', 'Missing unit/component test',     'Missing unit or component test coverage for production behavior'),
    ('TST-02', 'TST', 'Non-discriminating assertion',    'Tautological, weakened, or non-discriminating test assertion'),
    ('TST-03', 'TST', 'Missing fail-closed test',        'Missing negative, boundary, or fail-closed rejection test case'),
    ('TST-04', 'TST', 'Missing ratchet or saga test',    'Missing end-to-end saga, rollout, or incident ratchet regression test'),
    ('INT-01', 'INT', 'Integration mismatch',            'Cross-module, adapter, wire protocol, or database integration mismatch'),
    ('CFG-01', 'CFG', 'Configuration or ACL defect',     'Misconfigured manifest, ACL, RLS policy, policy digest, or overlay'),
    ('ENV-01', 'ENV', 'Environment or fixture drift',    'Environment, toolchain, host fixture, or runtime dependency drift'),
    ('GOV-01', 'GOV', 'Gate or authority bypass',        'Gate bypass, missing authorization, or unverified completion claim'),
    ('GOV-02', 'GOV', 'Fence or custody violation',      'Fence, branch ownership, or artifact provenance custody violation'),
    ('GOV-03', 'GOV', 'State and stage-fact conflation', 'Lifecycle work_state conflated with append-only stage facts or gates')
ON CONFLICT (code) DO NOTHING;

CREATE TABLE forge_kernel.defect_rcas (
    rca_id                   uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    owner_id                 text NOT NULL
                             CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                                AND pg_catalog.btrim(owner_id) <> ''),
    project_alias            text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary      text NOT NULL DEFAULT 'internal'
                             CHECK (visibility_boundary IN ('internal', 'external')),
    work_item_id             uuid,
    defect_id                uuid REFERENCES forge_kernel.branch_defects (defect_id),
    candidate_tree_sha       text CHECK (candidate_tree_sha IS NULL OR candidate_tree_sha ~ '^[0-9a-f]{40}$'),
    introduced_in            text NOT NULL
                             CHECK (pg_catalog.octet_length(introduced_in) BETWEEN 1 AND 256
                                AND pg_catalog.btrim(introduced_in) <> ''),
    discovery_source         text NOT NULL
                             CHECK (pg_catalog.octet_length(discovery_source) BETWEEN 1 AND 128
                                AND pg_catalog.btrim(discovery_source) <> ''),
    caught_at_stage          text NOT NULL
                             CHECK (pg_catalog.octet_length(caught_at_stage) BETWEEN 1 AND 64
                                AND pg_catalog.btrim(caught_at_stage) <> ''),
    expected_catch_stage     text NOT NULL
                             CHECK (pg_catalog.octet_length(expected_catch_stage) BETWEEN 1 AND 64
                                AND pg_catalog.btrim(expected_catch_stage) <> ''),
    defect_codes             text[] NOT NULL
                             CONSTRAINT defect_rcas_codes_nonempty_check
                             CHECK (pg_catalog.array_ndims(defect_codes) = 1
                                AND pg_catalog.cardinality(defect_codes) BETWEEN 1 AND 23),
    escape_root_cause        text NOT NULL
                             CHECK (pg_catalog.octet_length(escape_root_cause) BETWEEN 1 AND 4096
                                AND pg_catalog.btrim(escape_root_cause) <> ''),
    stage_ratchet_test       text CHECK (stage_ratchet_test IS NULL OR (
                                 pg_catalog.octet_length(stage_ratchet_test) BETWEEN 1 AND 1024
                                 AND pg_catalog.btrim(stage_ratchet_test) <> ''
                             )),
    evidence_artifact_sha256 text REFERENCES forge_kernel.artifacts (sha256),
    created_by               text NOT NULL
                             CHECK (pg_catalog.octet_length(created_by) BETWEEN 1 AND 128
                                AND pg_catalog.btrim(created_by) <> ''),
    created_at               timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    updated_at               timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    metadata                 jsonb NOT NULL DEFAULT '{}'::jsonb
                             CHECK (pg_catalog.jsonb_typeof(metadata) = 'object'
                                AND pg_catalog.octet_length(metadata::text) <= 32768),
    FOREIGN KEY (work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias)
);

CREATE INDEX defect_rcas_escape_stage_idx
    ON forge_kernel.defect_rcas (owner_id, project_alias, expected_catch_stage, caught_at_stage, created_at DESC);

CREATE INDEX defect_rcas_work_item_idx
    ON forge_kernel.defect_rcas (work_item_id)
    WHERE work_item_id IS NOT NULL;

CREATE INDEX defect_rcas_candidate_tree_idx
    ON forge_kernel.defect_rcas (owner_id, project_alias, candidate_tree_sha)
    WHERE candidate_tree_sha IS NOT NULL;

CREATE FUNCTION forge_kernel._validate_defect_rca_codes()
 RETURNS trigger
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_code     text;
    v_total    integer;
    v_distinct integer;
BEGIN
    IF NEW.defect_codes IS NULL OR pg_catalog.cardinality(NEW.defect_codes) = 0 THEN
        RAISE EXCEPTION 'defect_rcas.defect_codes must contain at least one taxonomy code'
            USING ERRCODE = '23514';
    END IF;

    SELECT count(*)::integer, count(DISTINCT u.code)::integer
      INTO v_total, v_distinct
      FROM pg_catalog.unnest(NEW.defect_codes) AS u(code);

    IF v_total <> v_distinct THEN
        RAISE EXCEPTION 'defect_rcas.defect_codes must not contain duplicate codes'
            USING ERRCODE = '23514';
    END IF;

    FOREACH v_code IN ARRAY NEW.defect_codes LOOP
        IF v_code IS NULL OR NOT EXISTS (
            SELECT 1
              FROM forge_kernel.defect_taxonomy t
             WHERE t.code = v_code
        ) THEN
            RAISE EXCEPTION 'unknown defect_taxonomy code: %', COALESCE(v_code, '<NULL>')
                USING ERRCODE = '23503';
        END IF;
    END LOOP;

    RETURN NEW;
END;
$fn$;

CREATE TRIGGER defect_rcas_validate_codes
    BEFORE INSERT OR UPDATE ON forge_kernel.defect_rcas
    FOR EACH ROW
    EXECUTE FUNCTION forge_kernel._validate_defect_rca_codes();

-- 6. Requirement contracts (spec SS4.1) + comprehension manifests (spec SS4.2).
CREATE TABLE forge_kernel.requirement_contracts (
    contract_id          uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    owner_id             text NOT NULL
                         CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                            AND pg_catalog.btrim(owner_id) <> ''),
    project_alias        text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary  text NOT NULL DEFAULT 'internal'
                         CHECK (visibility_boundary IN ('internal', 'external')),
    work_item_id         uuid NOT NULL,
    contract_version     integer NOT NULL DEFAULT 1 CHECK (contract_version >= 1),
    actor                text NOT NULL
                         CHECK (pg_catalog.octet_length(actor) BETWEEN 1 AND 256
                            AND pg_catalog.btrim(actor) <> ''),
    capability           text NOT NULL
                         CHECK (pg_catalog.octet_length(capability) BETWEEN 1 AND 1024
                            AND pg_catalog.btrim(capability) <> ''),
    preconditions        jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(preconditions) = 'array'
                            AND pg_catalog.octet_length(preconditions::text) <= 32768),
    inputs               jsonb NOT NULL DEFAULT '{}'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(inputs) IN ('object', 'array')
                            AND pg_catalog.octet_length(inputs::text) <= 32768),
    outputs              jsonb NOT NULL DEFAULT '{}'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(outputs) IN ('object', 'array')
                            AND pg_catalog.octet_length(outputs::text) <= 32768),
    invariants           jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(invariants) = 'array'
                            AND pg_catalog.octet_length(invariants::text) <= 32768),
    limits               jsonb NOT NULL DEFAULT '{}'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(limits) IN ('object', 'array')
                            AND pg_catalog.octet_length(limits::text) <= 32768),
    failure_modes        jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(failure_modes) IN ('object', 'array')
                            AND pg_catalog.octet_length(failure_modes::text) <= 32768),
    acceptance_criteria  jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(acceptance_criteria) = 'array'
                            AND pg_catalog.octet_length(acceptance_criteria::text) <= 65536),
    non_goals            jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(non_goals) = 'array'
                            AND pg_catalog.octet_length(non_goals::text) <= 32768),
    gaps_and_ambiguities jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(gaps_and_ambiguities) = 'array'
                            AND pg_catalog.octet_length(gaps_and_ambiguities::text) <= 32768),
    spec_digest          text NOT NULL CHECK (spec_digest ~ '^[0-9a-f]{64}$'),
    artifact_sha256      text REFERENCES forge_kernel.artifacts (sha256),
    authored_by          text NOT NULL
                         CHECK (pg_catalog.octet_length(authored_by) BETWEEN 1 AND 128
                            AND pg_catalog.btrim(authored_by) <> ''),
    approved_by          text CHECK (approved_by IS NULL OR (
                             pg_catalog.octet_length(approved_by) BETWEEN 1 AND 128
                             AND pg_catalog.btrim(approved_by) <> ''
                         )),
    approved_at          timestamptz,
    created_at           timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    UNIQUE (work_item_id, contract_version),
    UNIQUE (contract_id, owner_id, project_alias),
    FOREIGN KEY (work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias),
    CONSTRAINT requirement_contracts_approval_pair_check
        CHECK ((approved_by IS NULL) = (approved_at IS NULL))
);

CREATE INDEX requirement_contracts_scope_idx
    ON forge_kernel.requirement_contracts (owner_id, project_alias, work_item_id, contract_version DESC);

CREATE TABLE forge_kernel.comprehension_manifests (
    manifest_id          uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    owner_id             text NOT NULL
                         CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                            AND pg_catalog.btrim(owner_id) <> ''),
    project_alias        text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary  text NOT NULL DEFAULT 'internal'
                         CHECK (visibility_boundary IN ('internal', 'external')),
    work_item_id         uuid NOT NULL,
    contract_id          uuid,
    manifest_version     integer NOT NULL DEFAULT 1 CHECK (manifest_version >= 1),
    base_commit_oid      text NOT NULL CHECK (base_commit_oid ~ '^[0-9a-f]{40}$'),
    base_tree_sha        text CHECK (base_tree_sha IS NULL OR base_tree_sha ~ '^[0-9a-f]{40}$'),
    inspected_files      jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(inspected_files) = 'array'
                            AND pg_catalog.octet_length(inspected_files::text) <= 65536),
    observed_contracts   jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(observed_contracts) IN ('object', 'array')
                            AND pg_catalog.octet_length(observed_contracts::text) <= 65536),
    affected_consumers   jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(affected_consumers) = 'array'
                            AND pg_catalog.octet_length(affected_consumers::text) <= 32768),
    invariants_and_risks jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(invariants_and_risks) IN ('object', 'array')
                            AND pg_catalog.octet_length(invariants_and_risks::text) <= 32768),
    verified_assumptions jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(verified_assumptions) = 'array'
                            AND pg_catalog.octet_length(verified_assumptions::text) <= 32768),
    open_questions       jsonb NOT NULL DEFAULT '[]'::jsonb
                         CHECK (pg_catalog.jsonb_typeof(open_questions) = 'array'
                            AND pg_catalog.octet_length(open_questions::text) <= 32768),
    manifest_digest      text NOT NULL CHECK (manifest_digest ~ '^[0-9a-f]{64}$'),
    artifact_sha256      text REFERENCES forge_kernel.artifacts (sha256),
    authored_by          text NOT NULL
                         CHECK (pg_catalog.octet_length(authored_by) BETWEEN 1 AND 128
                            AND pg_catalog.btrim(authored_by) <> ''),
    created_at           timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    UNIQUE (work_item_id, manifest_version),
    FOREIGN KEY (work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias),
    FOREIGN KEY (contract_id, owner_id, project_alias)
        REFERENCES forge_kernel.requirement_contracts (contract_id, owner_id, project_alias)
);

CREATE INDEX comprehension_manifests_scope_idx
    ON forge_kernel.comprehension_manifests (owner_id, project_alias, work_item_id, manifest_version DESC);

-- 7. DORA-5 + TOC + DAG satisfaction + escape distribution views (PG16 security_invoker = true).
CREATE VIEW forge_kernel.work_dependency_satisfaction_v
    WITH (security_invoker = true) AS
SELECT d.owner_id,
       d.project_alias,
       d.work_item_id,
       d.depends_on_work_item_id,
       d.required_stage_fact,
       upstream.candidate_tree_sha AS upstream_candidate_tree_sha,
       (sf.fact_id IS NOT NULL) AS satisfied,
       sf.recorded_at AS satisfied_at
  FROM forge_kernel.work_dependencies d
  JOIN forge_kernel.work_items upstream
    ON upstream.work_item_id = d.depends_on_work_item_id
   AND upstream.owner_id = d.owner_id
   AND upstream.project_alias = d.project_alias
  LEFT JOIN forge_kernel.stage_facts sf
    ON sf.owner_id = d.owner_id
   AND sf.project_alias = d.project_alias
   AND sf.candidate_tree_sha = upstream.candidate_tree_sha
   AND sf.stage_fact = d.required_stage_fact;

CREATE VIEW forge_kernel.dora_metrics_v
    WITH (security_invoker = true) AS
WITH deployments AS (
    SELECT sf.owner_id,
           sf.project_alias,
           sf.candidate_tree_sha,
           sf.work_item_id,
           sf.recorded_at AS deployed_at,
           merged.recorded_at AS merged_at,
           qa.recorded_at AS qa_passed_at,
           wi.created_at AS work_created_at,
           (
               EXISTS (
                   SELECT 1
                     FROM forge_kernel.transition_block_decisions tbd
                    WHERE tbd.owner_id = sf.owner_id
                      AND tbd.project_alias = sf.project_alias
                      AND sf.work_item_id IS NOT NULL
                      AND tbd.work_item_id = sf.work_item_id
                      AND tbd.block_kind = 'stage_failure'
                      AND tbd.blocked_at >= sf.recorded_at
               )
               OR EXISTS (
                   SELECT 1
                     FROM forge_kernel.defect_rcas rca
                    WHERE rca.owner_id = sf.owner_id
                      AND rca.project_alias = sf.project_alias
                      AND (
                          (sf.work_item_id IS NOT NULL AND rca.work_item_id = sf.work_item_id)
                          OR rca.candidate_tree_sha = sf.candidate_tree_sha
                      )
                      AND rca.caught_at_stage IN ('stage4_qa', 'production')
               )
           ) AS failed_deployment,
           (
               COALESCE(wi.work_kind IN ('defect', 'incident'), false)
               OR EXISTS (
                   SELECT 1
                     FROM forge_kernel.defect_rcas rca
                    WHERE rca.owner_id = sf.owner_id
                      AND rca.project_alias = sf.project_alias
                      AND (
                          (sf.work_item_id IS NOT NULL AND rca.work_item_id = sf.work_item_id)
                          OR rca.candidate_tree_sha = sf.candidate_tree_sha
                      )
               )
           ) AS is_rework
      FROM forge_kernel.stage_facts sf
      LEFT JOIN forge_kernel.work_items wi
        ON wi.work_item_id = sf.work_item_id
       AND wi.owner_id = sf.owner_id
       AND wi.project_alias = sf.project_alias
      LEFT JOIN forge_kernel.stage_facts merged
        ON merged.owner_id = sf.owner_id
       AND merged.project_alias = sf.project_alias
       AND merged.candidate_tree_sha = sf.candidate_tree_sha
       AND merged.stage_fact = 'merged'
      LEFT JOIN forge_kernel.stage_facts qa
        ON qa.owner_id = sf.owner_id
       AND qa.project_alias = sf.project_alias
       AND qa.candidate_tree_sha = sf.candidate_tree_sha
       AND qa.stage_fact = 'qa_passed'
     WHERE sf.stage_fact = 'deployed'
),
deploy_agg AS (
    SELECT d.owner_id,
           d.project_alias,
           COUNT(*)::bigint AS deployment_count,
           GREATEST(
               EXTRACT(EPOCH FROM (MAX(d.deployed_at) - MIN(d.deployed_at)))::double precision / 86400.0,
               1.0::double precision
           ) AS active_span_days,
           COUNT(*)::double precision
               / GREATEST(
                   EXTRACT(EPOCH FROM (MAX(d.deployed_at) - MIN(d.deployed_at)))::double precision / 86400.0,
                   1.0::double precision
               ) AS deployment_frequency_per_day,
           AVG(
               EXTRACT(EPOCH FROM (d.deployed_at - COALESCE(d.merged_at, d.work_created_at, d.deployed_at)))::double precision
           ) AS lead_time_seconds_avg,
           pg_catalog.percentile_cont(0.5::double precision) WITHIN GROUP (
               ORDER BY EXTRACT(EPOCH FROM (d.deployed_at - COALESCE(d.merged_at, d.work_created_at, d.deployed_at)))::double precision
           ) AS lead_time_seconds_p50,
           (COUNT(*) FILTER (WHERE d.failed_deployment))::bigint AS failed_deployment_count,
           ((COUNT(*) FILTER (WHERE d.failed_deployment))::double precision * 100.0)
               / NULLIF(COUNT(*)::double precision, 0.0::double precision) AS change_fail_percentage,
           (COUNT(*) FILTER (WHERE d.is_rework))::bigint AS rework_deployment_count,
           ((COUNT(*) FILTER (WHERE d.is_rework))::double precision * 100.0)
               / NULLIF(COUNT(*)::double precision, 0.0::double precision) AS deployment_rework_rate_percentage
      FROM deployments d
     GROUP BY d.owner_id, d.project_alias
),
recovery_pairs AS (
    SELECT f.owner_id,
           f.project_alias,
           f.deployed_at AS failed_at,
           MIN(ok.deployed_at) AS recovered_at
      FROM deployments f
      JOIN deployments ok
        ON ok.owner_id = f.owner_id
       AND ok.project_alias = f.project_alias
       AND NOT ok.failed_deployment
       AND ok.deployed_at > f.deployed_at
     WHERE f.failed_deployment
     GROUP BY f.owner_id, f.project_alias, f.candidate_tree_sha, f.deployed_at
),
recovery_agg AS (
    SELECT rp.owner_id,
           rp.project_alias,
           COUNT(*)::bigint AS recovered_failure_count,
           AVG(
               EXTRACT(EPOCH FROM (rp.recovered_at - rp.failed_at))::double precision
           ) AS failed_deployment_recovery_seconds_avg,
           pg_catalog.percentile_cont(0.5::double precision) WITHIN GROUP (
               ORDER BY EXTRACT(EPOCH FROM (rp.recovered_at - rp.failed_at))::double precision
           ) AS failed_deployment_recovery_seconds_p50
      FROM recovery_pairs rp
     GROUP BY rp.owner_id, rp.project_alias
)
SELECT da.owner_id,
       da.project_alias,
       da.deployment_count,
       da.active_span_days,
       da.deployment_frequency_per_day,
       da.lead_time_seconds_avg,
       da.lead_time_seconds_p50,
       da.failed_deployment_count,
       da.change_fail_percentage,
       COALESCE(ra.recovered_failure_count, 0::bigint) AS recovered_failure_count,
       ra.failed_deployment_recovery_seconds_avg,
       ra.failed_deployment_recovery_seconds_p50,
       da.rework_deployment_count,
       da.deployment_rework_rate_percentage
  FROM deploy_agg da
  LEFT JOIN recovery_agg ra
    ON ra.owner_id = da.owner_id
   AND ra.project_alias = da.project_alias;

CREATE VIEW forge_kernel.toc_wip_aging_v
    WITH (security_invoker = true) AS
SELECT wi.owner_id,
       wi.project_alias,
       wi.work_state,
       COUNT(*)::bigint AS wip_count,
       MIN(EXTRACT(EPOCH FROM (pg_catalog.clock_timestamp() - wi.state_entered_at))::double precision) AS min_dwell_seconds,
       AVG(EXTRACT(EPOCH FROM (pg_catalog.clock_timestamp() - wi.state_entered_at))::double precision) AS avg_dwell_seconds,
       MAX(EXTRACT(EPOCH FROM (pg_catalog.clock_timestamp() - wi.state_entered_at))::double precision) AS max_dwell_seconds,
       pg_catalog.percentile_cont(0.95::double precision) WITHIN GROUP (
           ORDER BY EXTRACT(EPOCH FROM (pg_catalog.clock_timestamp() - wi.state_entered_at))::double precision
       ) AS p95_dwell_seconds,
       MIN(wi.state_entered_at) AS oldest_entered_at
  FROM forge_kernel.work_items wi
 WHERE wi.work_state <> 'done'
 GROUP BY wi.owner_id, wi.project_alias, wi.work_state;

CREATE VIEW forge_kernel.toc_authorization_gate_dwell_v
    WITH (security_invoker = true) AS
SELECT tbd.decision_id,
       tbd.owner_id,
       tbd.project_alias,
       tbd.work_item_id,
       tbd.transition,
       tbd.rule_id,
       tbd.policy_version,
       tbd.blocked_at,
       tbd.resolved_at,
       (tbd.resolved_at IS NULL) AS is_open,
       (COALESCE(tbd.resolved_at, pg_catalog.clock_timestamp()) - tbd.blocked_at) AS wait_dwell,
       EXTRACT(
           EPOCH FROM (COALESCE(tbd.resolved_at, pg_catalog.clock_timestamp()) - tbd.blocked_at)
       )::double precision AS wait_dwell_seconds
  FROM forge_kernel.transition_block_decisions tbd
 WHERE tbd.block_kind = 'authorization_gate';

CREATE VIEW forge_kernel.toc_authorization_gate_summary_v
    WITH (security_invoker = true) AS
SELECT tbd.owner_id,
       tbd.project_alias,
       COUNT(*)::bigint AS total_gate_decisions,
       (COUNT(*) FILTER (WHERE tbd.resolved_at IS NULL))::bigint AS open_gate_decisions,
       (COUNT(*) FILTER (WHERE tbd.resolved_at IS NOT NULL))::bigint AS resolved_gate_decisions,
       SUM(COALESCE(tbd.resolved_at, pg_catalog.clock_timestamp()) - tbd.blocked_at) AS total_wait_dwell,
       AVG(
           EXTRACT(EPOCH FROM (COALESCE(tbd.resolved_at, pg_catalog.clock_timestamp()) - tbd.blocked_at))::double precision
       ) AS avg_wait_dwell_seconds,
       MAX(
           EXTRACT(EPOCH FROM (COALESCE(tbd.resolved_at, pg_catalog.clock_timestamp()) - tbd.blocked_at))::double precision
       ) AS max_wait_dwell_seconds,
       pg_catalog.percentile_cont(0.95::double precision) WITHIN GROUP (
           ORDER BY EXTRACT(EPOCH FROM (COALESCE(tbd.resolved_at, pg_catalog.clock_timestamp()) - tbd.blocked_at))::double precision
       ) AS p95_wait_dwell_seconds
  FROM forge_kernel.transition_block_decisions tbd
 WHERE tbd.block_kind = 'authorization_gate'
 GROUP BY tbd.owner_id, tbd.project_alias;

CREATE VIEW forge_kernel.defect_escape_distribution_v
    WITH (security_invoker = true) AS
SELECT r.owner_id,
       r.project_alias,
       r.expected_catch_stage,
       r.caught_at_stage,
       dc.defect_code,
       t.category AS defect_category,
       COUNT(*)::bigint AS defect_count,
       (COUNT(*) FILTER (WHERE r.caught_at_stage <> r.expected_catch_stage))::bigint AS escaped_count
  FROM forge_kernel.defect_rcas r
 CROSS JOIN LATERAL pg_catalog.unnest(r.defect_codes) AS dc(defect_code)
  JOIN forge_kernel.defect_taxonomy t
    ON t.code = dc.defect_code
 GROUP BY r.owner_id,
          r.project_alias,
          r.expected_catch_stage,
          r.caught_at_stage,
          dc.defect_code,
          t.category;

-- 8. Fail-closed owner + visibility_boundary RLS on EVERY new forge_kernel base table,
--    plus explicit M59 default-ACL revocation from PUBLIC, muse_events, and homelab_mcp.
ALTER TABLE forge_kernel.work_items ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.stage_facts ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.transition_block_decisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.work_dependencies ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.defect_taxonomy ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.defect_rcas ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.requirement_contracts ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.comprehension_manifests ENABLE ROW LEVEL SECURITY;

CREATE POLICY work_items_boundary_isolation ON forge_kernel.work_items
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

CREATE POLICY stage_facts_boundary_isolation ON forge_kernel.stage_facts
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

CREATE POLICY transition_block_decisions_boundary_isolation ON forge_kernel.transition_block_decisions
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

CREATE POLICY work_dependencies_boundary_isolation ON forge_kernel.work_dependencies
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

CREATE POLICY defect_taxonomy_boundary_isolation ON forge_kernel.defect_taxonomy
    USING (
        pg_catalog.btrim(COALESCE(pg_catalog.current_setting('forge.kernel_owner', true), '')) <> ''
        AND pg_catalog.current_setting('forge.kernel_boundary', true) IN ('internal', 'external')
    )
    WITH CHECK (
        pg_catalog.btrim(COALESCE(pg_catalog.current_setting('forge.kernel_owner', true), '')) <> ''
        AND pg_catalog.current_setting('forge.kernel_boundary', true) IN ('internal', 'external')
    );

CREATE POLICY defect_rcas_boundary_isolation ON forge_kernel.defect_rcas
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

CREATE POLICY requirement_contracts_boundary_isolation ON forge_kernel.requirement_contracts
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

CREATE POLICY comprehension_manifests_boundary_isolation ON forge_kernel.comprehension_manifests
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

REVOKE ALL ON TABLE
    forge_kernel.work_items,
    forge_kernel.stage_facts,
    forge_kernel.transition_block_decisions,
    forge_kernel.work_dependencies,
    forge_kernel.defect_taxonomy,
    forge_kernel.defect_rcas,
    forge_kernel.requirement_contracts,
    forge_kernel.comprehension_manifests,
    forge_kernel.work_dependency_satisfaction_v,
    forge_kernel.dora_metrics_v,
    forge_kernel.toc_wip_aging_v,
    forge_kernel.toc_authorization_gate_dwell_v,
    forge_kernel.toc_authorization_gate_summary_v,
    forge_kernel.defect_escape_distribution_v
FROM PUBLIC;

REVOKE ALL ON FUNCTION
    forge_kernel._reject_stage_facts_mutation(),
    forge_kernel._reject_work_dependency_cycle(),
    forge_kernel._validate_defect_rca_codes()
FROM PUBLIC;

DO $acl$
DECLARE
    reader_role text;
BEGIN
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = reader_role) THEN
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON TABLE
                    forge_kernel.work_items,
                    forge_kernel.stage_facts,
                    forge_kernel.transition_block_decisions,
                    forge_kernel.work_dependencies,
                    forge_kernel.defect_taxonomy,
                    forge_kernel.defect_rcas,
                    forge_kernel.requirement_contracts,
                    forge_kernel.comprehension_manifests,
                    forge_kernel.work_dependency_satisfaction_v,
                    forge_kernel.dora_metrics_v,
                    forge_kernel.toc_wip_aging_v,
                    forge_kernel.toc_authorization_gate_dwell_v,
                    forge_kernel.toc_authorization_gate_summary_v,
                    forge_kernel.defect_escape_distribution_v
                 FROM %I',
                reader_role
            );
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON FUNCTION
                    forge_kernel._reject_stage_facts_mutation(),
                    forge_kernel._reject_work_dependency_cycle(),
                    forge_kernel._validate_defect_rca_codes()
                 FROM %I',
                reader_role
            );
        END IF;
    END LOOP;
END;
$acl$;

-- Runtime grants (least privilege; stage_facts is strictly append-only; defect_taxonomy is SELECT-only).
GRANT SELECT, INSERT, UPDATE ON
    forge_kernel.work_items,
    forge_kernel.transition_block_decisions,
    forge_kernel.defect_rcas,
    forge_kernel.requirement_contracts,
    forge_kernel.comprehension_manifests
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;

GRANT SELECT, INSERT, UPDATE, DELETE ON forge_kernel.work_dependencies
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;

GRANT SELECT, INSERT ON forge_kernel.stage_facts
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;

GRANT SELECT ON forge_kernel.defect_taxonomy
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy, forge_event_relay;

GRANT SELECT ON
    forge_kernel.work_items,
    forge_kernel.stage_facts,
    forge_kernel.transition_block_decisions,
    forge_kernel.work_dependencies,
    forge_kernel.defect_rcas,
    forge_kernel.requirement_contracts,
    forge_kernel.comprehension_manifests,
    forge_kernel.work_dependency_satisfaction_v,
    forge_kernel.dora_metrics_v,
    forge_kernel.toc_wip_aging_v,
    forge_kernel.toc_authorization_gate_dwell_v,
    forge_kernel.toc_authorization_gate_summary_v,
    forge_kernel.defect_escape_distribution_v
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy, forge_event_relay;
