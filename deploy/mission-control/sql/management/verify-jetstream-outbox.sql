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
    IF EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=71) THEN
        IF NOT EXISTS (SELECT FROM pg_proc p WHERE p.oid='forge_event_relay_api.record_max_delivery(text,text,bigint,bigint,uuid)'::regprocedure
            AND p.proowner='forge_agent_owner'::regrole AND p.prosecdef AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp']
            AND encode(sha256(convert_to(p.prosrc,'UTF8')),'hex')=CASE WHEN EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=72)
                THEN '1f504c3dd60f8ae56dd259091a76b31cfb80da5f852da889e2deee96f6fdb0ba' ELSE 'c9fe56d3ab1e7038f615674a8195fa2d9214fd97284329689d5b06dd19b87509' END
            AND has_function_privilege('forge_event_relay',p.oid,'EXECUTE')
            AND NOT EXISTS(SELECT FROM aclexplode(p.proacl) a WHERE a.grantee<>p.proowner
                AND (a.grantee<>'forge_event_relay'::regrole OR a.is_grantable)))
            OR NOT EXISTS (SELECT FROM pg_proc p WHERE p.oid='forge_event_relay_api.delivery_alerts_ready()'::regprocedure
                AND p.proowner='forge_agent_owner'::regrole AND p.prosecdef AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp']
                AND encode(sha256(convert_to(p.prosrc,'UTF8')),'hex')='eb8adab244cb0bb6f9da0c2c573e84f243a12f38a8d8827e829c3937aea6bf5a'
                AND has_function_privilege('forge_event_relay',p.oid,'EXECUTE') AND NOT EXISTS
                  (SELECT FROM aclexplode(p.proacl) a WHERE a.grantee<>p.proowner AND (a.grantee<>'forge_event_relay'::regrole OR a.is_grantable)))
            OR NOT EXISTS(SELECT FROM pg_trigger t JOIN pg_proc f ON f.oid=t.tgfoid
                WHERE t.tgrelid='forge_agent.jetstream_outbox'::regclass AND t.tgname='link_confirmed_delivery_alert' AND t.tgenabled='O'
                AND f.oid='forge_agent.link_confirmed_delivery_alert()'::regprocedure AND f.prosecdef AND f.proowner='forge_agent_owner'::regrole
                AND NOT EXISTS(SELECT FROM aclexplode(coalesce(f.proacl,acldefault('f',f.proowner))) a WHERE a.grantee<>f.proowner)
                AND f.proconfig=ARRAY['search_path=pg_catalog, pg_temp'] AND encode(sha256(convert_to(f.prosrc,'UTF8')),'hex')='6365740c7734737384f68a0c2181c06a7152d8df94e9dd2b0bab25442aa43a85')
            OR NOT EXISTS(SELECT FROM pg_class c WHERE c.oid='forge_coding_reconciler_api.task_delivery_alerts'::regclass
                AND c.relowner='forge_agent_owner'::regrole AND c.reloptions @> ARRAY['security_barrier=true']
                AND has_table_privilege('forge_coding_reconciler',c.oid,'SELECT') AND NOT EXISTS
                  (SELECT FROM aclexplode(c.relacl) a WHERE a.grantee<>c.relowner AND
                    (a.grantee<>'forge_coding_reconciler'::regrole OR a.privilege_type<>'SELECT' OR a.is_grantable)))
            OR EXISTS(SELECT FROM pg_class c, LATERAL aclexplode(coalesce(c.relacl,acldefault('r',c.relowner))) a
                WHERE c.oid='forge_agent.task_delivery_alerts'::regclass AND (c.relowner<>'forge_agent_owner'::regrole OR a.grantee<>c.relowner)) THEN
            RAISE EXCEPTION 'Max delivery alert privilege drift';
        END IF;
    END IF;
END;
$verify$;
