DO $verify$
BEGIN
    IF NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version = 61) THEN
        RETURN;
    END IF;
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations WHERE version = 61 AND name = 'jetstream_outbox'
    ) OR NOT has_schema_privilege('forge_event_relay', 'forge_event_relay_api', 'USAGE')
       OR has_schema_privilege('forge_event_relay', 'forge_event_relay_api', 'CREATE')
       OR has_schema_privilege('forge_event_relay', 'forge_agent', 'USAGE, CREATE')
       OR has_database_privilege('forge_event_relay', current_database(), 'CREATE, TEMP')
       OR NOT has_function_privilege('forge_event_relay', 'forge_event_relay_api.pending(uuid,integer)', 'EXECUTE')
       OR NOT has_function_privilege('forge_event_relay', 'forge_event_relay_api.confirm(uuid,uuid,text,bigint)', 'EXECUTE')
       OR has_function_privilege('forge_agent', 'forge_event_relay_api.pending(uuid,integer)', 'EXECUTE')
       OR has_function_privilege('forge_agent', 'forge_event_relay_api.confirm(uuid,uuid,text,bigint)', 'EXECUTE')
       OR NOT has_function_privilege('forge_coding_worker', 'forge_coding_worker_api.claim_dispatch(uuid,uuid,text,text,uuid)', 'EXECUTE')
       OR has_function_privilege('forge_event_relay', 'forge_coding_worker_api.claim_dispatch(uuid,uuid,text,text,uuid)', 'EXECUTE')
       OR has_function_privilege('forge_coding_worker', 'forge_agent.claim_jetstream_task(text,uuid,text[],text,uuid)', 'EXECUTE')
       OR EXISTS (
           SELECT FROM pg_catalog.pg_class relation
            WHERE relation.relnamespace = 'forge_agent'::regnamespace
              AND relation.relkind IN ('r', 'p', 'v', 'm')
              AND has_any_column_privilege('forge_event_relay', relation.oid, 'SELECT, INSERT, UPDATE, REFERENCES')
       )
    THEN
        RAISE EXCEPTION 'Unexpected JetStream relay identity or privileges';
    END IF;
    IF (SELECT prosrc FROM pg_proc WHERE oid = 'forge_agent.claim_jetstream_task(text,uuid,text[],text,uuid)'::regprocedure)
        IS DISTINCT FROM replace(
            (SELECT prosrc FROM pg_proc WHERE oid = 'forge_coding_worker_api.claim(text,uuid,text[])'::regprocedure),
            'WHERE t.status = ''queued''',
            'WHERE t.status = ''queued'' AND t.project_alias = dispatch_project AND t.id = dispatch_task'
        )
    THEN
        RAISE EXCEPTION 'JetStream task admission drift';
    END IF;
END;
$verify$;
