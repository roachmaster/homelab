-- Verify M88 authoritative workspace publish receipts, Publish order admission,
-- and atomic publication settlement privileges.
DO $verify$
DECLARE
    role_id oid;
    sig text;
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 88 AND name = 'workspace_publish_authority'
    ) THEN
        RETURN;
    END IF;

    IF pg_catalog.to_regclass('forge_kernel.workspace_publish_receipts') IS NULL THEN
        RAISE EXCEPTION 'Missing relation forge_kernel.workspace_publish_receipts';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_class c
         WHERE c.oid = 'forge_kernel.workspace_publish_receipts'::regclass
           AND c.relowner = 'forge_agent_owner'::regrole
           AND c.relrowsecurity
    ) THEN
        RAISE EXCEPTION 'Unexpected owner or disabled RLS on forge_kernel.workspace_publish_receipts';
    END IF;

    IF pg_catalog.has_table_privilege(
        'public',
        'forge_kernel.workspace_publish_receipts',
        'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
    ) THEN
        RAISE EXCEPTION 'Unexpected PUBLIC privilege on forge_kernel.workspace_publish_receipts';
    END IF;

    role_id := 'forge_workspace_supervisor'::regrole;
    FOREACH sig IN ARRAY ARRAY[
        'forge_workspace_supervisor_api.verified_publish_receipt(uuid,uuid,uuid)',
        'forge_workspace_supervisor_api.record_published(uuid,uuid,uuid,jsonb)'
    ] LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_proc p
             WHERE p.oid = sig::regprocedure
               AND p.proowner = 'forge_agent_owner'::regrole
               AND p.prosecdef
               AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
               AND pg_catalog.has_function_privilege(role_id, p.oid, 'EXECUTE')
               AND NOT pg_catalog.has_function_privilege('public', p.oid, 'EXECUTE')
        ) THEN
            RAISE EXCEPTION 'Workspace publish supervisor capability drift: %', sig;
        END IF;
    END LOOP;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_proc p
         WHERE p.oid = 'forge_agent.record_verified_publish_receipt(text,text,text,uuid,text,text)'::regprocedure
           AND p.proowner = 'forge_agent_owner'::regrole
           AND p.prosecdef
           AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
           AND pg_catalog.has_function_privilege('forge_agent', p.oid, 'EXECUTE')
           AND pg_catalog.has_function_privilege('forge_coding_reconciler', p.oid, 'EXECUTE')
           AND NOT pg_catalog.has_function_privilege('public', p.oid, 'EXECUTE')
    ) THEN
        RAISE EXCEPTION 'Missing or unsafe forge_agent.record_verified_publish_receipt';
    END IF;

    IF NOT pg_catalog.has_schema_privilege(role_id, 'forge_kernel', 'USAGE')
       OR pg_catalog.has_schema_privilege(role_id, 'forge_kernel', 'CREATE')
       OR NOT pg_catalog.has_table_privilege(role_id, 'forge_kernel.orchestrations', 'SELECT')
       OR NOT pg_catalog.has_table_privilege(role_id, 'forge_kernel.orchestrations', 'INSERT')
       OR NOT pg_catalog.has_table_privilege(role_id, 'forge_kernel.orchestrations', 'UPDATE')
       OR NOT pg_catalog.has_table_privilege(role_id, 'forge_kernel.sub_events', 'SELECT')
       OR NOT pg_catalog.has_table_privilege(role_id, 'forge_kernel.sub_events', 'INSERT')
       OR NOT pg_catalog.has_table_privilege(role_id, 'forge_kernel.outbox', 'SELECT')
       OR NOT pg_catalog.has_table_privilege(role_id, 'forge_kernel.outbox', 'INSERT')
       OR NOT pg_catalog.has_sequence_privilege(role_id, 'forge_kernel.outbox_outbox_seq_seq', 'USAGE')
       OR NOT pg_catalog.has_sequence_privilege(role_id, 'forge_kernel.outbox_outbox_seq_seq', 'SELECT')
       OR NOT pg_catalog.has_function_privilege(role_id, 'forge_kernel._sub_event_artifact_entitled(text)', 'EXECUTE')
       OR pg_catalog.has_table_privilege(role_id, 'forge_kernel.sub_events', 'UPDATE, DELETE, TRUNCATE')
       OR pg_catalog.has_table_privilege(role_id, 'forge_kernel.orchestrations', 'DELETE, TRUNCATE')
       OR pg_catalog.has_table_privilege(role_id, 'forge_kernel.artifacts', 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE')
       OR pg_catalog.has_table_privilege(role_id, 'forge_kernel.artifact_tx_proofs', 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE') THEN
        RAISE EXCEPTION 'Unexpected forge_workspace_supervisor kernel settlement privileges';
    END IF;
END;
$verify$;
