-- Verify Slice 1 FSM Event-Store Kernel (`forge_kernel`) ownership, RLS, and append-only ACLs.
DO $verify$
DECLARE
    tbl text;
    runtime_writer text;
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 83 AND name = 'fsm_event_kernel'
    ) THEN
        RAISE EXCEPTION 'Missing or unexpected migration 0083 (fsm_event_kernel)';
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

    -- Verify migration 0084 outbox boundary RLS and nonblank usage.model check.
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 84 AND name = 'fsm_kernel_outbox_boundary_rls'
    ) THEN
        RAISE EXCEPTION 'Missing or unexpected migration 0084 (fsm_kernel_outbox_boundary_rls)';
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

    -- Verify migration 0085 artifact boundary RLS and supporting lookup index.
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 85 AND name = 'fsm_kernel_artifact_boundary_rls'
    ) THEN
        RAISE EXCEPTION 'Missing or unexpected migration 0085 (fsm_kernel_artifact_boundary_rls)';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_class c
         WHERE c.oid = 'forge_kernel.artifacts'::regclass
           AND c.relrowsecurity
    ) THEN
        RAISE EXCEPTION 'Row-level security disabled on forge_kernel.artifacts';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_policies
         WHERE schemaname = 'forge_kernel'
           AND tablename = 'artifacts'
           AND policyname = 'artifacts_boundary_select'
           AND cmd = 'SELECT'
           AND qual LIKE '%sub_events%'
           AND qual LIKE '%orchestrations%'
           AND qual LIKE '%forge.kernel_owner%'
           AND qual LIKE '%forge.kernel_boundary%'
           AND qual LIKE '%_artifact_same_tx_proof%'
    ) THEN
        RAISE EXCEPTION 'Missing or incomplete boundary-enforcing policy artifacts_boundary_select on forge_kernel.artifacts';
    END IF;

    IF pg_catalog.to_regprocedure('forge_kernel._artifact_same_tx_proof(text)') IS NULL
       OR NOT pg_catalog.has_function_privilege(
            'forge_agent',
            'forge_kernel._artifact_same_tx_proof(text)',
            'EXECUTE'
       )
       OR pg_catalog.has_function_privilege(
            'public',
            'forge_kernel._artifact_same_tx_proof(text)',
            'EXECUTE'
       ) THEN
        RAISE EXCEPTION 'Missing same-transaction artifact proof helper or its EXECUTE grant';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_policies
         WHERE schemaname = 'forge_kernel'
           AND tablename = 'artifacts'
           AND policyname = 'artifacts_scoped_insert'
           AND cmd = 'INSERT'
           AND with_check LIKE '%forge.kernel_owner%'
           AND with_check LIKE '%forge.kernel_boundary%'
    ) THEN
        RAISE EXCEPTION 'Missing or incomplete scoped insert policy artifacts_scoped_insert on forge_kernel.artifacts';
    END IF;

    IF pg_catalog.to_regclass('forge_kernel.sub_events_artifact_sha256_idx') IS NULL THEN
        RAISE EXCEPTION 'Missing index forge_kernel.sub_events_artifact_sha256_idx';
    END IF;

    -- Verify migration 0086 direct-SQL sub_events artifact entitlement guard.
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 86 AND name = 'fsm_kernel_sub_events_artifact_entitlement'
    ) THEN
        RAISE EXCEPTION 'Missing or unexpected migration 0086 (fsm_kernel_sub_events_artifact_entitlement)';
    END IF;

    IF pg_catalog.to_regclass('forge_kernel.artifact_tx_proofs') IS NULL THEN
        RAISE EXCEPTION 'Missing relation forge_kernel.artifact_tx_proofs';
    END IF;
    IF EXISTS (
        SELECT FROM pg_catalog.pg_class c
         WHERE c.oid = 'forge_kernel.artifact_tx_proofs'::regclass
           AND c.relowner <> 'forge_agent_owner'::regrole
    ) OR pg_catalog.has_table_privilege(
        'public',
        'forge_kernel.artifact_tx_proofs',
        'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
    ) THEN
        RAISE EXCEPTION 'Unexpected owner or PUBLIC privilege on forge_kernel.artifact_tx_proofs';
    END IF;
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
        IF pg_catalog.has_table_privilege(
            runtime_writer,
            'forge_kernel.artifact_tx_proofs',
            'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) THEN
            RAISE EXCEPTION 'Unexpected runtime privilege on forge_kernel.artifact_tx_proofs for role %', runtime_writer;
        END IF;
    END LOOP;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_trigger t
         WHERE t.tgrelid = 'forge_kernel.artifacts'::regclass
           AND t.tgname = 'artifacts_record_insert_proof'
           AND NOT t.tgisinternal
    ) THEN
        RAISE EXCEPTION 'Missing BEFORE INSERT trigger artifacts_record_insert_proof on forge_kernel.artifacts';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_policies
         WHERE schemaname = 'forge_kernel'
           AND tablename = 'sub_events'
           AND policyname = 'sub_events_artifact_entitlement'
           AND permissive = 'RESTRICTIVE'
           AND cmd = 'INSERT'
           AND with_check LIKE '%_sub_event_artifact_entitled%'
    ) THEN
        RAISE EXCEPTION 'Missing or incomplete restrictive INSERT policy sub_events_artifact_entitlement on forge_kernel.sub_events';
    END IF;
END;
$verify$;
