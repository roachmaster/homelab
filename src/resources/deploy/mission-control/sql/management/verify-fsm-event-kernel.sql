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

    -- Verify migration 0084 outbox boundary RLS and nonblank usage.model check when applied.
    IF EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version = 84) THEN
        IF NOT EXISTS (
            SELECT FROM forge_agent.schema_migrations
             WHERE version = 84 AND name = 'fsm_kernel_outbox_boundary_rls'
        ) THEN
            RAISE EXCEPTION 'Unexpected migration 0084 name';
        END IF;

        IF EXISTS (
            SELECT FROM pg_catalog.pg_policies
             WHERE schemaname = 'forge_kernel'
               AND tablename = 'outbox'
               AND policyname = 'outbox_owner_isolation'
        ) THEN
            RAISE EXCEPTION 'Legacy owner-only policy outbox_owner_isolation must be dropped by migration 0084';
        END IF;

        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_policies
             WHERE schemaname = 'forge_kernel'
               AND tablename = 'outbox'
               AND policyname = 'outbox_boundary_isolation'
               AND qual LIKE '%forge.kernel_owner%'
               AND qual LIKE '%forge.kernel_boundary%'
               AND qual LIKE '%orchestrations%'
               AND with_check LIKE '%forge.kernel_owner%'
               AND with_check LIKE '%forge.kernel_boundary%'
               AND with_check LIKE '%orchestrations%'
        ) THEN
            RAISE EXCEPTION 'Missing or incomplete boundary-enforcing policy outbox_boundary_isolation on forge_kernel.outbox';
        END IF;

        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_constraint c
             WHERE c.conrelid = 'forge_kernel.sub_events'::regclass
               AND c.conname = 'sub_events_usage_model_nonblank_check'
               AND c.contype = 'c'
               AND c.convalidated
        ) THEN
            RAISE EXCEPTION 'Missing or unvalidated constraint sub_events_usage_model_nonblank_check on forge_kernel.sub_events';
        END IF;
    END IF;
END;
$verify$;
