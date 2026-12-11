-- Migration 0088: Authoritative workspace publish receipts, Publish order admission,
-- and atomic publication settlement into forge_kernel.{orchestrations,sub_events,outbox}.
--
-- Migrations 0065, 0074, 0076, 0077, 0080, and 0083..0087 remain untouched.

CREATE TABLE forge_kernel.workspace_publish_receipts (
    receipt_id          uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    owner_id            text NOT NULL
                        CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(owner_id) <> ''),
    project_alias       text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    agent               text NOT NULL CHECK (agent IN ('codex', 'grok', 'agy', 'muse')),
    source_lease        uuid NOT NULL UNIQUE REFERENCES forge_agent.workspace_verification_inputs (lease),
    verification_digest text NOT NULL
                        CHECK (verification_digest ~ '^[0-9a-f]{64}$'
                           AND verification_digest <> pg_catalog.repeat('0', 64)),
    target_ref          text NOT NULL CHECK (target_ref ~ '^refs/heads/feature/(codex|grok|agy|muse)$'),
    checkout            jsonb NOT NULL CHECK (pg_catalog.jsonb_typeof(checkout) = 'object'),
    verified_by         text NOT NULL
                        CHECK (pg_catalog.octet_length(verified_by) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(verified_by) <> ''),
    verified_at         timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    CHECK (target_ref = 'refs/heads/feature/' || agent)
);

CREATE INDEX workspace_publish_receipts_scope_idx
    ON forge_kernel.workspace_publish_receipts (owner_id, project_alias, agent, verified_at DESC);

ALTER TABLE forge_kernel.workspace_publish_receipts ENABLE ROW LEVEL SECURITY;

CREATE POLICY workspace_publish_receipts_internal_isolation
    ON forge_kernel.workspace_publish_receipts
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    );

REVOKE ALL ON TABLE forge_kernel.workspace_publish_receipts FROM PUBLIC;
DO $acl$
BEGIN
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'muse_events') THEN
        REVOKE ALL ON TABLE forge_kernel.workspace_publish_receipts FROM muse_events;
    END IF;
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'homelab_mcp') THEN
        REVOKE ALL ON TABLE forge_kernel.workspace_publish_receipts FROM homelab_mcp;
    END IF;
END;
$acl$;

-- Record an independently verified publication receipt derived strictly from a
-- stopped, bundle-ready workspace verification input (M80). Neither the proxy
-- nor a Publish order can supply its own checkout receipt.
CREATE FUNCTION forge_agent.record_verified_publish_receipt(
    p_owner text,
    p_project text,
    p_agent text,
    p_source_lease uuid,
    p_verification_digest text,
    p_verified_by text
)
RETURNS uuid
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $body$
DECLARE
    v_input      forge_agent.workspace_verification_inputs%ROWTYPE;
    v_order      forge_agent.workspace_job_orders%ROWTYPE;
    v_receipt    forge_kernel.workspace_publish_receipts%ROWTYPE;
    v_target_ref text;
BEGIN
    IF session_user NOT IN ('forge_agent', 'forge_coding_reconciler', 'forge_agent_owner')
       OR (session_user = 'forge_agent'
           AND pg_catalog.current_setting('forge.coding_owner', true) IS DISTINCT FROM p_owner) THEN
        RAISE EXCEPTION 'verified publish receipt scope denied' USING ERRCODE = '42501';
    END IF;

    IF p_owner IS NULL OR pg_catalog.btrim(p_owner) = ''
       OR p_project IS NULL OR (p_project ~ '^[A-Za-z0-9_.-]{1,64}$') IS NOT TRUE
       OR p_agent NOT IN ('codex', 'grok', 'agy', 'muse')
       OR p_source_lease IS NULL
       OR p_source_lease = '00000000-0000-0000-0000-000000000000'::uuid
       OR p_verification_digest IS NULL
       OR (p_verification_digest ~ '^[0-9a-f]{64}$') IS NOT TRUE
       OR p_verification_digest = pg_catalog.repeat('0', 64)
       OR p_verified_by IS NULL OR pg_catalog.btrim(p_verified_by) = ''
       OR pg_catalog.octet_length(p_verified_by) > 128 THEN
        RAISE EXCEPTION 'invalid verified publish receipt arguments' USING ERRCODE = '22023';
    END IF;

    SELECT i.* INTO v_input
      FROM forge_agent.workspace_verification_inputs i
      JOIN forge_agent.workspace_job_orders o USING (lease)
     WHERE i.lease = p_source_lease
       AND o.owner_id = p_owner
       AND o.project_alias = p_project
       AND o.agent = p_agent;
    IF NOT FOUND OR v_input.input_state <> 'bundle_ready' THEN
        RAISE EXCEPTION 'missing bundle-ready workspace verification input' USING ERRCODE = '42501';
    END IF;

    SELECT * INTO STRICT v_order
      FROM forge_agent.workspace_job_orders
     WHERE lease = p_source_lease;

    IF forge_agent.workspace_input_state(v_order.intent, v_order.lease, v_input.checkout)
       IS DISTINCT FROM 'bundle_ready' THEN
        RAISE EXCEPTION 'workspace verification input failed receipt validation' USING ERRCODE = '42501';
    END IF;

    v_target_ref := 'refs/heads/feature/' || p_agent;

    INSERT INTO forge_kernel.workspace_publish_receipts (
        owner_id,
        project_alias,
        agent,
        source_lease,
        verification_digest,
        target_ref,
        checkout,
        verified_by
    ) VALUES (
        p_owner,
        p_project,
        p_agent,
        p_source_lease,
        p_verification_digest,
        v_target_ref,
        v_input.checkout,
        p_verified_by
    )
    ON CONFLICT (source_lease) DO NOTHING;

    SELECT * INTO STRICT v_receipt
      FROM forge_kernel.workspace_publish_receipts
     WHERE source_lease = p_source_lease;

    IF (v_receipt.owner_id, v_receipt.project_alias, v_receipt.agent,
        v_receipt.verification_digest, v_receipt.target_ref, v_receipt.checkout)
       IS DISTINCT FROM
       (p_owner, p_project, p_agent,
        p_verification_digest, v_target_ref, v_input.checkout) THEN
        RAISE EXCEPTION 'verified publish receipt already exists with different digest or checkout'
            USING ERRCODE = '23505';
    END IF;

    RETURN v_receipt.receipt_id;
END;
$body$;

REVOKE ALL ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text)
    TO forge_agent, forge_coding_reconciler;

-- Extend workspace order admission to issue kind='Publish' orders bound to an
-- independently verified publication receipt in forge_kernel.workspace_publish_receipts.
-- Sync and Repair payloads remain byte-identical to M65.
CREATE OR REPLACE FUNCTION forge_agent.admit_workspace_job(
    p_owner text,
    p_project text,
    p_agent text,
    p_holder uuid,
    p_lease uuid,
    p_kind text,
    p_main text
)
RETURNS jsonb
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $body$
DECLARE
    w            forge_agent.workspace_sync%ROWTYPE;
    o            forge_agent.workspace_job_orders%ROWTYPE;
    r            forge_kernel.workspace_publish_receipts%ROWTYPE;
    writer       jsonb;
    request      jsonb;
    v_receipt_id uuid;
BEGIN
    IF pg_catalog.current_setting('forge.coding_owner', true) IS DISTINCT FROM p_owner
       OR session_user <> 'forge_agent' THEN
        RAISE EXCEPTION 'workspace job scope denied' USING ERRCODE = '42501';
    END IF;

    SELECT * INTO STRICT w
      FROM forge_agent.workspace_sync
     WHERE (owner_id, project_alias, agent) = (p_owner, p_project, p_agent)
       FOR UPDATE;

    writer := w.state->'writer'->p_kind;
    IF p_kind NOT IN ('Sync', 'Repair', 'Publish')
       OR writer->>'holder' IS DISTINCT FROM p_holder::text
       OR writer->>'lease' IS DISTINCT FROM p_lease::text
       OR writer#>>'{target,revision}' IS DISTINCT FROM p_main
       OR p_main IS NULL OR p_holder IS NULL OR p_lease IS NULL OR writer IS NULL THEN
        RAISE EXCEPTION 'workspace job no longer owns this lease' USING ERRCODE = '42501';
    END IF;

    IF p_kind = 'Publish' THEN
        BEGIN
            v_receipt_id := (writer->>'verification_receipt_id')::uuid;
        EXCEPTION WHEN invalid_text_representation THEN
            RAISE EXCEPTION 'missing verified publication receipt' USING ERRCODE = '42501';
        END;

        IF v_receipt_id IS NULL
           OR v_receipt_id = '00000000-0000-0000-0000-000000000000'::uuid THEN
            RAISE EXCEPTION 'missing verified publication receipt' USING ERRCODE = '42501';
        END IF;

        SELECT * INTO r
          FROM forge_kernel.workspace_publish_receipts
         WHERE receipt_id = v_receipt_id
           AND owner_id = p_owner
           AND project_alias = p_project
           AND agent = p_agent
           AND target_ref = 'refs/heads/feature/' || p_agent
           AND checkout#>>'{attempt,main_revision}' = p_main;

        IF NOT FOUND THEN
            RAISE EXCEPTION 'missing verified publication receipt' USING ERRCODE = '42501';
        END IF;

        request := jsonb_build_object(
            'kind', 'Publish',
            'assignment', jsonb_build_object(
                'scope', jsonb_build_object('owner', p_owner, 'project', p_project, 'agent', p_agent),
                'namespace', w.namespace,
                'claim', w.claim,
                'branch', 'feature/' || p_agent
            ),
            'main', p_main,
            'lease', p_lease,
            'repair', NULL::jsonb,
            'publish', jsonb_build_object(
                'receipt_id', r.receipt_id,
                'target_ref', r.target_ref,
                'verification_digest', r.verification_digest
            )
        );
    ELSE
        request := jsonb_build_object(
            'kind', p_kind,
            'assignment', jsonb_build_object(
                'scope', jsonb_build_object('owner', p_owner, 'project', p_project, 'agent', p_agent),
                'namespace', w.namespace,
                'claim', w.claim,
                'branch', 'feature/' || p_agent
            ),
            'main', p_main,
            'lease', p_lease,
            'repair', CASE WHEN p_kind = 'Repair' THEN w.state->'repair' ELSE NULL END
        );
    END IF;

    INSERT INTO forge_agent.workspace_job_orders (lease, owner_id, project_alias, agent, intent)
    VALUES (p_lease, p_owner, p_project, p_agent, request)
    ON CONFLICT (lease) DO NOTHING;

    SELECT * INTO STRICT o
      FROM forge_agent.workspace_job_orders
     WHERE lease = p_lease;

    IF (o.owner_id, o.project_alias, o.agent, o.intent)
       IS DISTINCT FROM (p_owner, p_project, p_agent, request) THEN
        RAISE EXCEPTION 'workspace job lease already identifies another intent';
    END IF;

    RETURN jsonb_build_object(
        'intent', o.intent,
        'job_uid', o.job_uid,
        'pod_uid', o.pod_uid,
        'result', o.result
    );
END;
$body$;

REVOKE ALL ON FUNCTION forge_agent.admit_workspace_job(text, text, text, uuid, uuid, text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_agent.admit_workspace_job(text, text, text, uuid, uuid, text, text) TO forge_agent;

-- Read the independently verified publication receipt from the authority table
-- for a bound Publish writer Pod so the supervisor projects it separately from order.json.
CREATE FUNCTION forge_workspace_supervisor_api.verified_publish_receipt(
    p_lease uuid,
    p_job uuid,
    p_pod uuid
)
RETURNS jsonb
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $sql$
DECLARE
    w            forge_agent.workspace_sync%ROWTYPE;
    o            forge_agent.workspace_job_orders%ROWTYPE;
    r            forge_kernel.workspace_publish_receipts%ROWTYPE;
    v_receipt_id uuid;
BEGIN
    IF p_lease IS NULL OR p_job IS NULL OR p_pod IS NULL OR p_job = p_pod
       OR '00000000-0000-0000-0000-000000000000'::uuid IN (p_lease, p_job, p_pod) THEN
        RETURN NULL;
    END IF;

    SELECT ws.* INTO w
      FROM forge_agent.workspace_sync ws
      JOIN forge_agent.workspace_job_orders j USING (owner_id, project_alias, agent)
     WHERE j.lease = p_lease;
    IF NOT FOUND OR w.owner_id <> 'mission-control' OR w.project_alias <> 'homelab'
       OR w.namespace <> 'cicd' OR w.agent NOT IN ('codex', 'grok', 'agy', 'muse')
       OR w.claim <> 'forge-' || w.agent || '-proxy-smoke-workspace' THEN
        RETURN NULL;
    END IF;

    SELECT * INTO STRICT o
      FROM forge_agent.workspace_job_orders
     WHERE lease = p_lease;

    IF o.intent->>'kind' IS DISTINCT FROM 'Publish'
       OR o.job_uid IS DISTINCT FROM p_job
       OR o.pod_uid IS DISTINCT FROM p_pod
       OR o.result IS NOT NULL
       OR o.stopped_observation IS NOT NULL
       OR w.state->'writer'->'Publish'->>'lease' IS DISTINCT FROM p_lease::text THEN
        RETURN NULL;
    END IF;

    BEGIN
        v_receipt_id := (o.intent#>>'{publish,receipt_id}')::uuid;
    EXCEPTION WHEN invalid_text_representation THEN
        RETURN NULL;
    END;

    SELECT * INTO r
      FROM forge_kernel.workspace_publish_receipts
     WHERE receipt_id = v_receipt_id
       AND owner_id = o.owner_id
       AND project_alias = o.project_alias
       AND agent = o.agent
       AND target_ref = o.intent#>>'{publish,target_ref}'
       AND verification_digest = o.intent#>>'{publish,verification_digest}'
       AND checkout#>>'{attempt,main_revision}' = o.intent->>'main';

    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    RETURN jsonb_build_object(
        'receipt_id', r.receipt_id,
        'lease', p_lease,
        'source_lease', r.source_lease,
        'target_ref', r.target_ref,
        'verification_digest', r.verification_digest,
        'receipt', r.checkout
    );
END;
$sql$;

REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.verified_publish_receipt(uuid, uuid, uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.verified_publish_receipt(uuid, uuid, uuid)
    TO forge_workspace_supervisor;

-- Settle a stopped Publish writer Pod against its bound order and authoritative
-- verified receipt. Runs inside the supervisor's transaction alongside
-- record_branch_published_in_tx so order terminal update + kernel event + outbox
-- wake commit atomically. M74 record_stop remains untouched.
CREATE FUNCTION forge_workspace_supervisor_api.record_published(
    p_lease uuid,
    p_job uuid,
    p_pod uuid,
    p_evidence jsonb
)
RETURNS jsonb
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $sql$
DECLARE
    w              forge_agent.workspace_sync%ROWTYPE;
    o              forge_agent.workspace_job_orders%ROWTYPE;
    r              forge_kernel.workspace_publish_receipts%ROWTYPE;
    disposition    text := p_evidence#>>'{outcome,status}';
    outcome        jsonb := p_evidence->'outcome';
    specimen       jsonb := p_evidence->'pod';
    pair           record;
    item           jsonb;
    exits          jsonb;
    names          text[];
    exit_state     jsonb;
    writer_message text;
    v_receipt_id   uuid;
    v_replayed     boolean := false;
BEGIN
    IF p_lease IS NULL OR p_job IS NULL OR p_pod IS NULL OR p_job = p_pod
       OR '00000000-0000-0000-0000-000000000000'::uuid IN (p_lease, p_job, p_pod)
       OR disposition IS DISTINCT FROM 'published'
       OR jsonb_typeof(p_evidence) IS DISTINCT FROM 'object'
       OR octet_length(p_evidence::text) > 4194304
       OR jsonb_typeof(outcome) IS DISTINCT FROM 'object'
       OR jsonb_typeof(specimen) IS DISTINCT FROM 'object'
       OR p_evidence#>>'{pod,metadata,namespace}' IS DISTINCT FROM 'cicd'
       OR p_evidence#>>'{pod,metadata,uid}' IS DISTINCT FROM p_pod::text
       OR specimen#>>'{status,phase}' IS DISTINCT FROM 'Succeeded'
       OR specimen->>'apiVersion' IS DISTINCT FROM 'v1'
       OR specimen->>'kind' IS DISTINCT FROM 'Pod'
       OR specimen#>>'{status,reason}' IN ('NodeLost', 'NodeShutdown', 'ContainerStatusUnknown')
       OR (p_evidence#>'{pod,metadata,ownerReferences}' @> jsonb_build_array(jsonb_build_object(
           'apiVersion', 'batch/v1', 'kind', 'Job', 'uid', p_job, 'controller', true))) IS NOT TRUE THEN
        RETURN NULL;
    END IF;
    IF p_evidence - ARRAY['pod', 'outcome'] <> '{}'::jsonb
       OR outcome - ARRAY['status', 'ref_name', 'before_oid', 'after_oid', 'tree_sha', 'verification_digest'] <> '{}'::jsonb
       OR EXISTS (
            SELECT FROM unnest(ARRAY['status', 'ref_name', 'before_oid', 'after_oid', 'tree_sha', 'verification_digest']) k
             WHERE jsonb_typeof(outcome->k) IS DISTINCT FROM 'string'
       )
       OR (SELECT count(*) FROM jsonb_array_elements(specimen#>'{metadata,ownerReferences}') ref_item
            WHERE ref_item->'controller' = 'true'::jsonb) <> 1 THEN
        RETURN NULL;
    END IF;

    FOR pair IN SELECT * FROM (VALUES
        ('containers', 'containerStatuses'),
        ('initContainers', 'initContainerStatuses'),
        ('ephemeralContainers', 'ephemeralContainerStatuses')
    ) p(declared, observed) LOOP
        names := ARRAY[]::text[];
        IF jsonb_typeof(COALESCE(specimen->'spec'->pair.declared, '[]')) IS DISTINCT FROM 'array'
           OR jsonb_typeof(COALESCE(specimen->'status'->pair.observed, '[]')) IS DISTINCT FROM 'array' THEN
            RETURN NULL;
        END IF;
        FOR item IN SELECT value FROM jsonb_array_elements(COALESCE(specimen->'spec'->pair.declared, '[]')) LOOP
            IF NULLIF(item->>'name', '') IS NULL OR item->>'name' = ANY(names) THEN RETURN NULL; END IF;
            names := array_append(names, item->>'name');
        END LOOP;
        IF pair.declared = 'containers' AND NOT ('writer' = ANY(names)) THEN RETURN NULL; END IF;
        exits := COALESCE(specimen->'status'->pair.observed, '[]');
        FOR item IN SELECT value FROM jsonb_array_elements(exits) LOOP
            exit_state := item#>'{state,terminated}';
            IF ((item->>'name') = ANY(names)) IS NOT TRUE
               OR exit_state IS NULL
               OR item->'state' IS DISTINCT FROM jsonb_build_object('terminated', exit_state)
               OR (exit_state->>'finishedAt' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T.+Z$') IS NOT TRUE
               OR exit_state->>'finishedAt' LIKE '0001-%'
               OR exit_state->>'reason' IN ('NodeLost', 'ContainerStatusUnknown')
               OR (jsonb_typeof(exit_state->'exitCode') = 'number'
                   AND (exit_state->>'exitCode')::numeric BETWEEN 0 AND 255) IS NOT TRUE THEN
                RETURN NULL;
            END IF;
            names := array_remove(names, item->>'name');
            IF pair.declared = 'containers' AND item->>'name' = 'writer' THEN
                IF exit_state->'exitCode' <> '0'::jsonb THEN RETURN NULL; END IF;
                writer_message := exit_state->>'message';
            END IF;
        END LOOP;
        IF cardinality(names) <> 0 THEN RETURN NULL; END IF;
    END LOOP;

    IF writer_message IS NULL OR octet_length(writer_message) > 4096 THEN RETURN NULL; END IF;
    BEGIN
        IF writer_message::jsonb IS DISTINCT FROM outcome THEN RETURN NULL; END IF;
    EXCEPTION WHEN invalid_text_representation THEN
        RETURN NULL;
    END;

    SELECT ws.* INTO w
      FROM forge_agent.workspace_sync ws
      JOIN forge_agent.workspace_job_orders j USING (owner_id, project_alias, agent)
     WHERE j.lease = p_lease
       FOR UPDATE OF ws;
    IF NOT FOUND OR w.owner_id <> 'mission-control' OR w.project_alias <> 'homelab'
       OR w.namespace <> 'cicd' OR w.agent NOT IN ('codex', 'grok', 'agy', 'muse')
       OR w.claim <> 'forge-' || w.agent || '-proxy-smoke-workspace' THEN
        RETURN NULL;
    END IF;

    SELECT * INTO STRICT o
      FROM forge_agent.workspace_job_orders
     WHERE lease = p_lease
       FOR UPDATE;

    IF o.intent->>'kind' IS DISTINCT FROM 'Publish'
       OR o.job_uid IS DISTINCT FROM p_job
       OR o.pod_uid IS DISTINCT FROM p_pod
       OR w.state->'writer'->'Publish'->>'lease' IS DISTINCT FROM p_lease::text THEN
        RETURN NULL;
    END IF;

    BEGIN
        v_receipt_id := (o.intent#>>'{publish,receipt_id}')::uuid;
    EXCEPTION WHEN invalid_text_representation THEN
        RETURN NULL;
    END;

    SELECT * INTO r
      FROM forge_kernel.workspace_publish_receipts
     WHERE receipt_id = v_receipt_id
       AND owner_id = o.owner_id
       AND project_alias = o.project_alias
       AND agent = o.agent
       AND target_ref = o.intent#>>'{publish,target_ref}'
       AND verification_digest = o.intent#>>'{publish,verification_digest}'
       AND checkout#>>'{attempt,main_revision}' = o.intent->>'main';

    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    IF outcome->>'ref_name' IS DISTINCT FROM r.target_ref
       OR outcome->>'before_oid' IS DISTINCT FROM r.checkout->>'fetched_feature'
       OR outcome->>'after_oid' IS DISTINCT FROM r.checkout->>'candidate'
       OR outcome->>'tree_sha' IS DISTINCT FROM r.checkout->>'candidate_tree'
       OR outcome->>'verification_digest' IS DISTINCT FROM r.verification_digest THEN
        RETURN NULL;
    END IF;

    IF o.stopped_observation IS NOT NULL THEN
        IF o.stopped_observation = p_evidence AND o.result = p_evidence THEN
            v_replayed := true;
        ELSE
            RETURN NULL;
        END IF;
    ELSIF o.result IS NOT NULL THEN
        RETURN NULL;
    ELSE
        UPDATE forge_agent.workspace_job_orders
           SET stopped_observation = p_evidence,
               result = p_evidence
         WHERE lease = p_lease;
    END IF;

    RETURN jsonb_build_object(
        'owner_id', w.owner_id,
        'project_alias', w.project_alias,
        'agent', w.agent,
        'repository', 'roachmaster/homelab',
        'ref_name', r.target_ref,
        'before_oid', r.checkout->>'fetched_feature',
        'after_oid', r.checkout->>'candidate',
        'tree_sha', r.checkout->>'candidate_tree',
        'verification_digest', r.verification_digest,
        'receipt_id', r.receipt_id,
        'replayed', v_replayed
    );
END;
$sql$;

REVOKE ALL ON FUNCTION forge_workspace_supervisor_api.record_published(uuid, uuid, uuid, jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_workspace_supervisor_api.record_published(uuid, uuid, uuid, jsonb)
    TO forge_workspace_supervisor;

-- Grant minimal append-only forge_kernel privileges to forge_workspace_supervisor
-- so PgWriterGrants commits record_published + record_branch_published_in_tx in
-- one atomic transaction. Preserves verify-fsm-event-kernel.sql invariants
-- (zero UPDATE/DELETE/TRUNCATE on sub_events/artifacts; zero DELETE/TRUNCATE on
-- orchestrations; zero access to artifact_tx_proofs).
GRANT USAGE ON SCHEMA forge_kernel TO forge_workspace_supervisor;
GRANT SELECT, INSERT, UPDATE ON forge_kernel.orchestrations TO forge_workspace_supervisor;
GRANT SELECT, INSERT ON forge_kernel.sub_events, forge_kernel.outbox TO forge_workspace_supervisor;
GRANT USAGE, SELECT ON SEQUENCE forge_kernel.outbox_outbox_seq_seq TO forge_workspace_supervisor;
GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_artifact_entitled(text) TO forge_workspace_supervisor;
