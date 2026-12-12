-- Verify M89 candidate-bound verified workspace publish receipt overload
-- privileges and SECURITY DEFINER invariants (while preserving M88's 6-arg overload).
DO $verify$
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 89 AND name = 'workspace_publish_candidate_binding'
    ) THEN
        RETURN;
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_proc p
         WHERE p.oid = 'forge_agent.record_verified_publish_receipt(text,text,text,uuid,text,text,text,text)'::regprocedure
           AND p.proowner = 'forge_agent_owner'::regrole
           AND p.prosecdef
           AND p.prorettype = 'uuid'::regtype
           AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
           AND pg_catalog.has_function_privilege('forge_agent', p.oid, 'EXECUTE')
           AND pg_catalog.has_function_privilege('forge_coding_reconciler', p.oid, 'EXECUTE')
           AND NOT pg_catalog.has_function_privilege('public', p.oid, 'EXECUTE')
    ) THEN
        RAISE EXCEPTION 'Missing or unsafe 8-argument forge_agent.record_verified_publish_receipt';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_proc p
         WHERE p.oid = 'forge_agent.record_verified_publish_receipt(text,text,text,uuid,text,text)'::regprocedure
           AND p.proowner = 'forge_agent_owner'::regrole
           AND p.prosecdef
           AND p.prorettype = 'uuid'::regtype
           AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
    ) THEN
        RAISE EXCEPTION 'M0088 6-argument forge_agent.record_verified_publish_receipt must remain intact';
    END IF;
END;
$verify$;
