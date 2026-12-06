-- Enrollment is explicit. A new owner only contributes future task events.
CREATE TABLE forge_agent.jetstream_relay_owners (
    owner_id text PRIMARY KEY CHECK (owner_id ~ '^[ -~]{1,128}$' AND btrim(owner_id) <> '')
);

-- Task payloads stay in coding_events. This table records a routing snapshot
-- and the confirmation of publication for each enrolled event.
CREATE TABLE forge_agent.jetstream_outbox (
    event_id uuid PRIMARY KEY,
    owner_id text NOT NULL,
    coding_event_id uuid UNIQUE REFERENCES forge_agent.coding_events(event_id) ON DELETE CASCADE,
    profile text,
    release_version text,
    release_roles text[],
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    reserved_by uuid,
    reserved_until timestamptz,
    published_at timestamptz,
    stream_sequence bigint,
    CHECK (
        (coding_event_id IS NOT NULL AND coding_event_id = event_id
            AND profile IS NOT NULL AND release_version IS NULL AND release_roles IS NULL)
        OR (coding_event_id IS NULL AND profile IS NULL
            AND release_version IS NOT NULL AND release_roles IS NOT NULL)
    ),
    CHECK ((reserved_by IS NULL) = (reserved_until IS NULL)),
    CHECK ((published_at IS NULL) = (stream_sequence IS NULL)),
    CHECK (stream_sequence > 0)
);

CREATE INDEX jetstream_outbox_pending
    ON forge_agent.jetstream_outbox(owner_id, created_at, event_id)
    WHERE published_at IS NULL;
REVOKE ALL ON forge_agent.jetstream_outbox, forge_agent.jetstream_relay_owners FROM PUBLIC;

CREATE FUNCTION forge_agent.capture_jetstream_task_event()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
BEGIN
    INSERT INTO forge_agent.jetstream_outbox(event_id, owner_id, coding_event_id, profile)
    SELECT NEW.event_id, NEW.owner_id, NEW.event_id, task.agent_profile
      FROM forge_agent.coding_tasks task
      JOIN forge_agent.jetstream_relay_owners enrollment ON enrollment.owner_id = task.owner_id
     WHERE (task.owner_id, task.project_alias, task.id) = (NEW.owner_id, NEW.project_alias, NEW.task_id)
       AND task.status = 'queued';
    RETURN NEW;
END;
$fn$;
REVOKE ALL ON FUNCTION forge_agent.capture_jetstream_task_event() FROM PUBLIC;

CREATE TRIGGER capture_jetstream_task_event AFTER INSERT ON forge_agent.coding_events
    FOR EACH ROW WHEN (NEW.event_kind IN ('queued', 'resumed'))
    EXECUTE FUNCTION forge_agent.capture_jetstream_task_event();

CREATE SCHEMA forge_event_relay_api AUTHORIZATION forge_agent_owner;
REVOKE ALL ON SCHEMA forge_event_relay_api FROM PUBLIC;
GRANT USAGE ON SCHEMA forge_event_relay_api TO forge_event_relay;

CREATE FUNCTION forge_event_relay_api.pending(relay_session uuid, batch_size integer)
RETURNS TABLE(event_id uuid, task_id uuid, profile text, release_version text, release_roles text[])
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE owner_scope text := current_setting('forge.coding_owner', true);
BEGIN
    IF session_user <> 'forge_event_relay' OR NOT EXISTS (
        SELECT FROM forge_agent.jetstream_relay_owners enrollment WHERE enrollment.owner_id = owner_scope
    ) THEN
        RAISE EXCEPTION 'JetStream relay owner scope denied' USING ERRCODE = '42501';
    END IF;
    IF relay_session IS NULL OR relay_session = '00000000-0000-0000-0000-000000000000'
       OR batch_size IS NULL OR batch_size NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'Invalid JetStream batch request' USING ERRCODE = '22023';
    END IF;

    RETURN QUERY
    WITH available AS (
        SELECT item.event_id
          FROM forge_agent.jetstream_outbox item
         WHERE item.owner_id = owner_scope AND item.published_at IS NULL
           AND (item.reserved_by IS NULL OR item.reserved_by = relay_session
                OR item.reserved_until <= clock_timestamp())
         ORDER BY item.created_at, item.event_id
         LIMIT batch_size
         FOR UPDATE SKIP LOCKED
    ), reserved AS (
        UPDATE forge_agent.jetstream_outbox item
           SET reserved_by = relay_session, reserved_until = clock_timestamp() + interval '2 minutes'
          FROM available
         WHERE item.event_id = available.event_id
         RETURNING item.*
    )
    SELECT item.event_id, event.task_id, item.profile, item.release_version, item.release_roles
      FROM reserved item
      LEFT JOIN forge_agent.coding_events event ON event.event_id = item.coding_event_id
     ORDER BY item.created_at, item.event_id;
END;
$fn$;

CREATE FUNCTION forge_event_relay_api.confirm(relay_session uuid, published_event uuid, stream text, sequence bigint)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE owner_scope text := current_setting('forge.coding_owner', true);
BEGIN
    IF session_user <> 'forge_event_relay' OR NOT EXISTS (
        SELECT FROM forge_agent.jetstream_relay_owners enrollment WHERE enrollment.owner_id = owner_scope
    ) THEN
        RAISE EXCEPTION 'JetStream relay owner scope denied' USING ERRCODE = '42501';
    END IF;
    IF relay_session IS NULL OR published_event IS NULL OR sequence IS NULL OR sequence <= 0
       OR stream IS NULL OR stream NOT IN ('FORGE_TASKS', 'FORGE_RELEASES') THEN
        RAISE EXCEPTION 'Invalid JetStream publication receipt' USING ERRCODE = '22023';
    END IF;

    UPDATE forge_agent.jetstream_outbox item
       SET published_at = clock_timestamp(), stream_sequence = sequence,
           reserved_by = NULL, reserved_until = NULL
     WHERE item.event_id = published_event AND item.owner_id = owner_scope
       AND (item.coding_event_id IS NULL) = (stream = 'FORGE_RELEASES')
       AND item.published_at IS NULL AND item.reserved_by = relay_session;
    RETURN FOUND OR EXISTS (
        SELECT FROM forge_agent.jetstream_outbox item
         WHERE item.event_id = published_event AND item.owner_id = owner_scope
           AND (item.coding_event_id IS NULL) = (stream = 'FORGE_RELEASES')
           AND item.stream_sequence = sequence
    );
END;
$fn$;

REVOKE ALL ON FUNCTION forge_event_relay_api.pending(uuid, integer),
    forge_event_relay_api.confirm(uuid, uuid, text, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_event_relay_api.pending(uuid, integer),
    forge_event_relay_api.confirm(uuid, uuid, text, bigint) TO forge_event_relay;

-- Keep the existing admission and lease construction in one installed body.
-- The private variant adds an exact task predicate to the already verified
-- worker claim. Preserve the ordinary queue claim and its historical checks.
DO $derive_exact_claim$
DECLARE
    definition text := pg_get_functiondef('forge_coding_worker_api.claim(text,uuid,text[])'::regprocedure);
    ordinary_header constant text := 'CREATE OR REPLACE FUNCTION forge_coding_worker_api.claim(p_worker_id text, p_incarnation uuid, p_allowed_profiles text[])';
    targeted_header constant text := 'CREATE FUNCTION forge_agent.claim_jetstream_task(p_worker_id text, p_incarnation uuid, p_allowed_profiles text[], dispatch_project text, dispatch_task uuid)';
    row_selector constant text := 'WHERE t.status = ''queued''';
    exact_selector constant text := 'WHERE t.status = ''queued'' AND t.project_alias = dispatch_project AND t.id = dispatch_task';
BEGIN
    IF NOT starts_with(definition, ordinary_header) OR
       length(definition) - length(replace(definition, row_selector, '')) <> length(row_selector) THEN
        RAISE EXCEPTION 'Unexpected coding worker claim contract for JetStream';
    END IF;
    EXECUTE targeted_header || replace(substr(definition, length(ordinary_header) + 1), row_selector, exact_selector);
END;
$derive_exact_claim$;
REVOKE ALL ON FUNCTION forge_agent.claim_jetstream_task(text, uuid, text[], text, uuid) FROM PUBLIC;

CREATE FUNCTION forge_coding_worker_api.claim_dispatch(
    dispatch_event uuid, dispatch_task uuid, dispatch_profile text, worker_id text, incarnation uuid
)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE
    owner_scope text := current_setting('forge.coding_owner', true);
    dispatch_project text;
    dispatch_sequence bigint;
    task forge_agent.coding_tasks%ROWTYPE;
    claimed jsonb;
BEGIN
    IF dispatch_event IS NULL OR dispatch_task IS NULL OR dispatch_profile IS NULL
       OR worker_id IS NULL OR worker_id !~ '^[A-Za-z0-9_.-]{1,64}$' OR incarnation IS NULL THEN
        RAISE EXCEPTION 'Invalid JetStream task claim request' USING ERRCODE = '22023';
    END IF;
    -- The broker can deliver an event before the relay records its receipt.
    -- The committed outbox row is the dispatch authority at either point.
    SELECT event.project_alias, event.sequence
      INTO dispatch_project, dispatch_sequence
      FROM forge_agent.jetstream_outbox item
      JOIN forge_agent.jetstream_relay_owners enrollment ON enrollment.owner_id = item.owner_id
      JOIN forge_agent.coding_events event ON event.event_id = item.coding_event_id
     WHERE item.event_id = dispatch_event AND item.owner_id = owner_scope AND item.profile = dispatch_profile
       AND event.owner_id = owner_scope AND event.task_id = dispatch_task;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'JetStream dispatch scope denied' USING ERRCODE = '42501';
    END IF;
    SELECT current_task.* INTO task
      FROM forge_agent.coding_tasks current_task
     WHERE (current_task.owner_id, current_task.project_alias, current_task.id) =
           (owner_scope, dispatch_project, dispatch_task)
     FOR UPDATE SKIP LOCKED;
    IF NOT FOUND THEN
        RETURN jsonb_build_object('disposition', 'deferred');
    END IF;
    IF NOT EXISTS (
        SELECT FROM forge_agent.coding_worker_grants grant_row
         WHERE (grant_row.worker_role, grant_row.owner_id, grant_row.project_alias, grant_row.agent_profile, grant_row.mode) =
               (session_user, owner_scope, dispatch_project, dispatch_profile, task.mode)
    ) THEN
        RAISE EXCEPTION 'JetStream worker scope denied' USING ERRCODE = '42501';
    END IF;
    IF task.status <> 'queued' OR task.agent_profile <> dispatch_profile OR EXISTS (
        SELECT FROM forge_agent.coding_events later
        WHERE (later.owner_id, later.project_alias, later.task_id) = (owner_scope, dispatch_project, dispatch_task)
          AND later.event_kind IN ('queued', 'resumed') AND later.sequence > dispatch_sequence
    ) THEN
        RETURN jsonb_build_object('disposition', 'resolved');
    END IF;

    claimed := forge_agent.claim_jetstream_task(worker_id, incarnation, ARRAY[dispatch_profile], dispatch_project, dispatch_task);
    IF claimed IS NULL THEN
        RETURN jsonb_build_object('disposition', 'deferred');
    END IF;
    RETURN jsonb_build_object('disposition', 'acquired', 'lease', claimed);
END;
$fn$;
REVOKE ALL ON FUNCTION forge_coding_worker_api.claim_dispatch(uuid, uuid, text, text, uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_coding_worker_api.claim_dispatch(uuid, uuid, text, text, uuid) TO forge_coding_worker;
