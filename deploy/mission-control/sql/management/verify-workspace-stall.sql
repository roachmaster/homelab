DO $verify$
DECLARE role_id oid; f record; rel regclass;
BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=75) THEN RETURN; END IF;
    role_id:='forge_workspace_supervisor'::regrole;
    FOREACH rel IN ARRAY ARRAY['forge_workspace_supervisor_api.workspace_observation_gaps'::regclass,
         'forge_workspace_supervisor_api.workspace_stall_dead_letters'::regclass] LOOP
        IF NOT EXISTS(SELECT FROM pg_class WHERE oid=rel AND relowner='forge_agent_owner'::regrole)
           OR has_any_column_privilege(role_id,rel,'SELECT,INSERT,UPDATE,REFERENCES')
           OR has_table_privilege(role_id,rel,'DELETE,TRUNCATE,TRIGGER') THEN
            RAISE EXCEPTION 'workspace stall storage privilege drift: %',rel;
        END IF;
    END LOOP;
    FOR f IN SELECT * FROM (VALUES
        ('forge_workspace_supervisor_api.probe(uuid,uuid,uuid,boolean)',true,'9a742569cb8940e5892cb5a0ca69df77a9bd1a6cc66fff3eaa3cc59dd61d10e3'),
        ('forge_workspace_supervisor_api.close_observation_gap()',false,'87ab75e6bf287201b7425cadbc1e637c0c4cc7aad5178e467a74dec0eae80638')
    ) v(signature,callable,digest) LOOP
        IF NOT EXISTS(SELECT FROM pg_proc p WHERE oid=f.signature::regprocedure AND proowner='forge_agent_owner'::regrole
            AND prosecdef AND proconfig=ARRAY['search_path=pg_catalog, pg_temp']
            AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')=f.digest
            AND has_function_privilege(role_id,p.oid,'EXECUTE')=f.callable
            AND NOT EXISTS(SELECT FROM aclexplode(COALESCE(p.proacl,acldefault('f',p.proowner))) a
              WHERE a.grantee<>p.proowner AND NOT (f.callable AND a.grantee=role_id AND NOT a.is_grantable))) THEN
            RAISE EXCEPTION 'workspace stall capability drift: %',f.signature;
        END IF;
    END LOOP;
    IF NOT EXISTS(SELECT FROM pg_trigger WHERE tgrelid='forge_agent.workspace_job_orders'::regclass AND
      tgname='close_workspace_observation_gap' AND tgenabled='O' AND
      tgfoid='forge_workspace_supervisor_api.close_observation_gap()'::regprocedure) THEN
        RAISE EXCEPTION 'missing workspace diagnostic recovery trigger';
    END IF;
END; $verify$;
