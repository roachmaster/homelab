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
    IF EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=66) AND NOT EXISTS (
        SELECT FROM pg_proc p WHERE p.oid='forge_event_relay_api.prune_confirmed(integer)'::regprocedure
           AND p.proowner='forge_agent_owner'::regrole AND p.prosecdef
           AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp']
           AND (SELECT array_agg(grantee ORDER BY grantee)
                  FROM aclexplode(p.proacl) WHERE privilege_type='EXECUTE')
               = (SELECT array_agg(id ORDER BY id) FROM unnest(ARRAY[
                    'forge_event_relay'::regrole::oid,'forge_agent_owner'::regrole::oid]) allowed(id))
           AND NOT EXISTS (SELECT FROM aclexplode(p.proacl) WHERE grantee<>'forge_agent_owner'::regrole AND is_grantable)
    ) THEN
        RAISE EXCEPTION 'Unexpected JetStream retention privileges';
    END IF;
    IF EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=67) AND
       (SELECT count(*) FROM pg_proc p WHERE p.oid IN (
            'forge_event_relay_api.pending_workspace(uuid,integer)'::regprocedure,
            'forge_event_relay_api.confirm_workspace(uuid,uuid,text,bigint)'::regprocedure)
         AND p.proowner='forge_agent_owner'::regrole AND p.prosecdef
         AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp']
         AND (SELECT array_agg(grantee ORDER BY grantee) FROM aclexplode(p.proacl)
              WHERE privilege_type='EXECUTE') = (SELECT array_agg(id ORDER BY id)
              FROM unnest(ARRAY['forge_agent_owner'::regrole::oid,'forge_event_relay'::regrole::oid]) admitted(id))
         AND NOT EXISTS (SELECT FROM aclexplode(p.proacl) WHERE grantee<>'forge_agent_owner'::regrole AND is_grantable)) <> 2
    THEN
        RAISE EXCEPTION 'Unexpected workspace relay authority';
    END IF;
END;
$verify$;
