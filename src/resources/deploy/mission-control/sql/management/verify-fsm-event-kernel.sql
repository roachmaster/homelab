-- Verify Slice 1 FSM Event-Store Kernel (`forge_kernel`) ownership, RLS, and append-only ACLs.
DO $verify$
DECLARE
    tbl text;
    runtime_writer text;
BEGIN
    IF NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version = 83) THEN
        RETURN;
    END IF;
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 83 AND name = 'fsm_event_kernel'
    ) THEN
        RAISE EXCEPTION 'Unexpected migration 0083 name';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_namespace
         WHERE nspname = 'forge_kernel'
           AND nspowner = 'forge_agent_owner'::regrole
    ) OR pg_catalog.has_schema_privilege('public', 'forge_kernel', 'USAGE, CREATE') THEN
        RAISE EXCEPTION 'Unexpected forge_kernel schema owner or PUBLIC privilege';
    END IF;

    FOREACH tbl IN ARRAY ARRAY[
        'frozen_policies',
        'principals',
        'capability_grants',
        'orchestrations',
        'artifacts',
        'sub_events',
        'outbox'
    ] LOOP
        IF pg_catalog.to_regclass('forge_kernel.' || tbl) IS NULL THEN
            RAISE EXCEPTION 'Missing relation forge_kernel.%', tbl;
        END IF;
        IF EXISTS (
            SELECT FROM pg_catalog.pg_class c
             WHERE c.oid = ('forge_kernel.' || tbl)::regclass
               AND c.relowner <> 'forge_agent_owner'::regrole
        ) THEN
            RAISE EXCEPTION 'Unexpected owner on forge_kernel.%', tbl;
        END IF;
        IF pg_catalog.has_table_privilege(
            'public',
            'forge_kernel.' || tbl,
            'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) THEN
            RAISE EXCEPTION 'Unexpected PUBLIC privilege on forge_kernel.%', tbl;
        END IF;
    END LOOP;

    -- Verify RLS is enabled on orchestrations, sub_events, and outbox.
    FOREACH tbl IN ARRAY ARRAY['orchestrations', 'sub_events', 'outbox'] LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_class c
             WHERE c.oid = ('forge_kernel.' || tbl)::regclass
               AND c.relrowsecurity
        ) THEN
            RAISE EXCEPTION 'Row-level security disabled on forge_kernel.%', tbl;
        END IF;
    END LOOP;

    -- Verify append-only immutability: no runtime login role may UPDATE or DELETE sub_events or artifacts,
    -- and no runtime login role may DELETE orchestrations.
    FOREACH runtime_writer IN ARRAY ARRAY[
        'forge_agent',
        'forge_coding_worker',
        'forge_coding_reconciler',
        'forge_gpu_worker',
        'forge_event_relay',
        'forge_pg_proxy',
        'muse_proxy_writer',
        'forge_workspace_supervisor'
    ] LOOP
        IF pg_catalog.has_table_privilege(runtime_writer, 'forge_kernel.sub_events', 'UPDATE, DELETE, TRUNCATE')
           OR pg_catalog.has_table_privilege(runtime_writer, 'forge_kernel.artifacts', 'UPDATE, DELETE, TRUNCATE')
           OR pg_catalog.has_table_privilege(runtime_writer, 'forge_kernel.orchestrations', 'DELETE, TRUNCATE') THEN
            RAISE EXCEPTION 'Append-only kernel privilege violated for role %', runtime_writer;
        END IF;
    END LOOP;
END;
$verify$;
