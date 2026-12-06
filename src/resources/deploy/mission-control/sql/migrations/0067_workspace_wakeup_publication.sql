-- The merge trigger already writes the desired revision and its wakeup together.
-- Publication owns only these reservation and broker acknowledgment fields.
ALTER TABLE forge_agent.workspace_merge_wakeups
    ADD COLUMN reserved_by uuid,
    ADD COLUMN reserved_until timestamptz,
    ADD CHECK ((reserved_by IS NULL) = (reserved_until IS NULL));

CREATE FUNCTION forge_event_relay_api.pending_workspace(relay_session uuid, batch_size integer)
RETURNS TABLE(event_id uuid, project_alias text)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE owner_scope text := current_setting('forge.coding_owner', true);
BEGIN
    IF session_user <> 'forge_event_relay' OR NOT EXISTS (
        SELECT FROM forge_agent.jetstream_relay_owners WHERE owner_id = owner_scope
    ) THEN
        RAISE EXCEPTION 'Workspace relay scope denied' USING ERRCODE = '42501';
    END IF;
    IF relay_session IS NULL OR relay_session = '00000000-0000-0000-0000-000000000000'
        OR batch_size IS NULL OR batch_size NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'Invalid workspace relay request' USING ERRCODE = '22023';
    END IF;
    RETURN QUERY WITH available AS (
        SELECT w.event_id FROM forge_agent.workspace_merge_wakeups w
         WHERE w.owner_id = owner_scope AND w.published_at IS NULL
           AND (w.reserved_by IS NULL OR w.reserved_by = relay_session OR w.reserved_until <= clock_timestamp())
         ORDER BY w.observed_at, w.event_id LIMIT batch_size FOR UPDATE SKIP LOCKED
    ), reserved AS (
        UPDATE forge_agent.workspace_merge_wakeups w SET reserved_by = relay_session,
               reserved_until = clock_timestamp() + interval '2 minutes'
          FROM available a WHERE w.event_id = a.event_id RETURNING w.event_id, w.project_alias, w.observed_at
    ) SELECT r.event_id,r.project_alias FROM reserved r ORDER BY r.observed_at,r.event_id;
END;
$fn$;

CREATE FUNCTION forge_event_relay_api.confirm_workspace(relay_session uuid, published_event uuid, stream text, sequence bigint)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
DECLARE owner_scope text := current_setting('forge.coding_owner', true);
BEGIN
    IF session_user <> 'forge_event_relay' OR NOT EXISTS (
        SELECT FROM forge_agent.jetstream_relay_owners WHERE owner_id = owner_scope
    ) THEN
        RAISE EXCEPTION 'Workspace relay scope denied' USING ERRCODE = '42501';
    END IF;
    IF relay_session IS NULL OR relay_session='00000000-0000-0000-0000-000000000000'
       OR published_event IS NULL OR stream IS DISTINCT FROM 'FORGE_WORKSPACES'
       OR sequence IS NULL OR sequence < 1 THEN
        RAISE EXCEPTION 'Invalid workspace acknowledgment' USING ERRCODE = '22023';
    END IF;
    UPDATE forge_agent.workspace_merge_wakeups w SET published_at=clock_timestamp(),
           stream_sequence=sequence, reserved_by=NULL, reserved_until=NULL
     WHERE w.owner_id=owner_scope AND w.event_id=published_event AND w.published_at IS NULL
       AND w.reserved_by=relay_session;
    RETURN FOUND OR EXISTS (
        SELECT FROM forge_agent.workspace_merge_wakeups w
         WHERE w.owner_id=owner_scope AND w.event_id=published_event AND w.stream_sequence=sequence
    );
END;
$fn$;

REVOKE ALL ON FUNCTION forge_event_relay_api.pending_workspace(uuid,integer),
    forge_event_relay_api.confirm_workspace(uuid,uuid,text,bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_event_relay_api.pending_workspace(uuid,integer),
    forge_event_relay_api.confirm_workspace(uuid,uuid,text,bigint) TO forge_event_relay;
