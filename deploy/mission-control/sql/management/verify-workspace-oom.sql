-- Verify the restricted controller capability, including its terminal evidence checks.
DO $verify$
DECLARE role_id oid; signature regprocedure;
BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=76) THEN RETURN; END IF;
    role_id:='forge_workspace_supervisor'::regrole;
    signature:='forge_workspace_supervisor_api.record_oom(uuid,uuid,uuid,jsonb)'::regprocedure;
    IF NOT EXISTS(SELECT FROM pg_proc p WHERE oid=signature AND proowner='forge_agent_owner'::regrole
        AND prosecdef AND proconfig=ARRAY['search_path=pg_catalog, pg_temp']
        AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')='0a9e8b8727cb3c602eb54e1169c2fbac93fbad4b3c7c4527ff8b254a2f97e614'
        AND has_function_privilege(role_id,p.oid,'EXECUTE')
        AND NOT EXISTS(SELECT FROM aclexplode(COALESCE(p.proacl,acldefault('f',p.proowner))) a
          WHERE a.grantee<>p.proowner AND NOT (a.grantee=role_id AND NOT a.is_grantable))) THEN
        RAISE EXCEPTION 'workspace OOM stop capability drift';
    END IF;
END; $verify$;
