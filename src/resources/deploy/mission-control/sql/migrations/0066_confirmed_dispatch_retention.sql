-- Publication history retains the exact worker scope and broker receipt. The
-- wide scheduling row and its reservation/index entries can be reclaimed.
CREATE TABLE forge_agent.retired_dispatch (
    event_id uuid PRIMARY KEY REFERENCES forge_agent.coding_events(event_id) ON DELETE CASCADE,
    profile text NOT NULL,
    stream_sequence bigint NOT NULL CHECK (stream_sequence > 0)
);
REVOKE ALL ON forge_agent.retired_dispatch FROM PUBLIC;
CREATE INDEX jetstream_outbox_confirmed_tasks ON forge_agent.jetstream_outbox
    (owner_id,published_at,event_id) WHERE published_at IS NOT NULL AND coding_event_id IS NOT NULL;

CREATE FUNCTION forge_event_relay_api.prune_confirmed(batch_size integer)
RETURNS integer LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE owner_scope text := current_setting('forge.coding_owner',true);
        removed integer;
BEGIN
    IF session_user <> 'forge_event_relay' OR NOT EXISTS(
        SELECT FROM forge_agent.jetstream_relay_owners WHERE owner_id=owner_scope
    ) THEN RAISE EXCEPTION 'JetStream retention owner scope denied' USING ERRCODE='42501'; END IF;
    IF batch_size IS NULL OR batch_size NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'invalid retention batch size' USING ERRCODE='22023';
    END IF;
    WITH candidates AS MATERIALIZED (
        SELECT o.event_id,o.profile,o.stream_sequence
          FROM forge_agent.jetstream_outbox o
          JOIN forge_agent.coding_events e ON e.event_id=o.coding_event_id AND e.owner_id=o.owner_id
          JOIN forge_agent.coding_tasks t ON (t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id)
         WHERE o.owner_id=owner_scope AND o.published_at < statement_timestamp()-interval '30 days'
           AND (t.status IN ('cancelled','completed','failed') OR EXISTS (
               SELECT FROM forge_agent.coding_events newer
                WHERE (newer.owner_id,newer.project_alias,newer.task_id)=(e.owner_id,e.project_alias,e.task_id)
                  AND newer.event_kind IN ('queued','resumed') AND newer.sequence>e.sequence))
         ORDER BY o.published_at,o.event_id LIMIT batch_size FOR UPDATE OF o SKIP LOCKED
    ), remembered AS (
        INSERT INTO forge_agent.retired_dispatch(event_id,profile,stream_sequence)
        SELECT event_id,profile,stream_sequence FROM candidates RETURNING event_id
    )
    DELETE FROM forge_agent.jetstream_outbox o USING remembered r WHERE o.event_id=r.event_id;
    GET DIAGNOSTICS removed = ROW_COUNT;
    RETURN removed;
END;
$fn$;
REVOKE ALL ON FUNCTION forge_event_relay_api.prune_confirmed(integer) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_event_relay_api.prune_confirmed(integer) TO forge_event_relay;

CREATE OR REPLACE FUNCTION forge_coding_worker_api.claim_dispatch(
    dispatch_event uuid, dispatch_task uuid, dispatch_profile text, worker_id text, incarnation uuid
)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE
    owner_scope text := current_setting('forge.coding_owner', true);
    dispatch_project text;
    dispatch_sequence bigint;
    task forge_agent.coding_tasks%ROWTYPE;
    claimed jsonb;
    retired boolean;
BEGIN
    IF dispatch_event IS NULL OR dispatch_task IS NULL OR dispatch_profile IS NULL
       OR worker_id IS NULL OR worker_id !~ '^[A-Za-z0-9_.-]{1,64}$' OR incarnation IS NULL THEN
        RAISE EXCEPTION 'Invalid JetStream task claim request' USING ERRCODE = '22023';
    END IF;
    SELECT e.project_alias,e.sequence,o.event_id IS NULL
      INTO dispatch_project,dispatch_sequence,retired
      FROM forge_agent.coding_events e
      JOIN forge_agent.jetstream_relay_owners enrollment ON enrollment.owner_id=e.owner_id
      LEFT JOIN forge_agent.jetstream_outbox o ON o.coding_event_id=e.event_id AND o.owner_id=e.owner_id
     WHERE e.event_id=dispatch_event AND e.owner_id=owner_scope AND e.task_id=dispatch_task
       AND (o.profile=dispatch_profile OR (o.event_id IS NULL AND EXISTS (
           SELECT FROM forge_agent.retired_dispatch r
            WHERE r.event_id=e.event_id AND r.profile=dispatch_profile)));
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
    IF retired OR task.status <> 'queued' OR task.agent_profile <> dispatch_profile OR EXISTS (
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

CREATE OR REPLACE FUNCTION forge_event_relay_api.confirm(relay_session uuid, published_event uuid, stream text, sequence bigint)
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
    ) OR (stream='FORGE_TASKS' AND EXISTS (
        SELECT FROM forge_agent.retired_dispatch r
          JOIN forge_agent.coding_events e ON e.event_id=r.event_id
         WHERE r.event_id=published_event AND e.owner_id=owner_scope AND r.stream_sequence=$4
    ));
END;
$fn$;
