DO $verify$
DECLARE role_id oid; f record; rel regclass;
BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=77) THEN RETURN; END IF;
    role_id:='forge_workspace_supervisor'::regrole;
    FOREACH rel IN ARRAY ARRAY['forge_workspace_supervisor_api.index_recovery'::regclass] LOOP
        IF NOT EXISTS(SELECT FROM pg_class WHERE oid=rel AND relowner='forge_agent_owner'::regrole)
           OR has_any_column_privilege(role_id,rel,'SELECT,INSERT,UPDATE,REFERENCES')
           OR has_table_privilege(role_id,rel,'DELETE,TRUNCATE,TRIGGER') THEN
            RAISE EXCEPTION 'workspace lock recovery storage privilege drift: %',rel;
        END IF;
    END LOOP;
    FOR f IN SELECT * FROM (VALUES
        ('forge_workspace_supervisor_api.remember_oom()',false,'c9f8ae7ea9a99e8690e58957ea82221fc2eb6c2bd621014b2fcc49dd3a8bfb41'),
        ('forge_workspace_supervisor_api.bind_next_writer()',false,'83528dc1a63be6f978ea04f5ed0e758fe5ab160335f5853253e2e2f7b92c0fcb'),
        ('forge_workspace_supervisor_api.writer_grant(uuid,uuid,uuid)',true,'aba4fc072939c9a7ae61de99718b4988ab262f508c0a2406bff15a5830939eb0')
    ) v(signature,callable,digest) LOOP
        IF NOT EXISTS(SELECT FROM pg_proc p WHERE oid=f.signature::regprocedure AND proowner='forge_agent_owner'::regrole
            AND prosecdef AND proconfig=ARRAY['search_path=pg_catalog, pg_temp']
            AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')=f.digest
            AND has_function_privilege(role_id,p.oid,'EXECUTE')=f.callable
            AND NOT EXISTS(SELECT FROM aclexplode(COALESCE(p.proacl,acldefault('f',p.proowner))) a
              WHERE a.grantee<>p.proowner AND NOT (f.callable AND a.grantee=role_id AND NOT a.is_grantable))) THEN
            RAISE EXCEPTION 'workspace lock recovery capability drift: %',f.signature;
        END IF;
    END LOOP;
    FOR f IN SELECT * FROM (VALUES
        ('forge_agent.workspace_job_orders','remember_exact_oom','forge_workspace_supervisor_api.remember_oom()'),
        ('forge_agent.workspace_sync','bind_workspace_lock_successor','forge_workspace_supervisor_api.bind_next_writer()')
    ) v(relname,tname,signature) LOOP
        IF NOT EXISTS(SELECT FROM pg_trigger WHERE tgrelid=f.relname::regclass AND tgname=f.tname
            AND tgenabled='O' AND tgfoid=f.signature::regprocedure) THEN
            RAISE EXCEPTION 'missing workspace recovery trigger: %',f.tname;
        END IF;
    END LOOP;
END; $verify$;
