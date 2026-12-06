DO $verify$ DECLARE role_id oid; f record; BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=74) THEN RETURN; END IF;
    SELECT oid INTO STRICT role_id FROM pg_roles WHERE rolname='forge_workspace_supervisor'
      AND rolcanlogin AND NOT (rolinherit OR rolsuper OR rolbypassrls OR rolcreaterole OR rolcreatedb OR rolreplication);
    IF EXISTS(SELECT FROM pg_auth_members WHERE member=role_id OR roleid=role_id)
       OR has_schema_privilege(role_id,'forge_workspace_supervisor_api','CREATE')
       OR NOT has_schema_privilege(role_id,'forge_workspace_supervisor_api','USAGE')
       OR has_any_column_privilege(role_id,'forge_agent.workspace_job_orders','SELECT,INSERT,UPDATE,REFERENCES')
       OR has_table_privilege(role_id,'forge_agent.workspace_job_orders','DELETE,TRUNCATE,TRIGGER')
       OR has_any_column_privilege(role_id,'forge_agent.workspace_sync','SELECT,INSERT,UPDATE,REFERENCES') THEN
        RAISE EXCEPTION 'unexpected workspace supervisor privileges';
    END IF;
    FOR f IN SELECT * FROM (VALUES
        ('forge_workspace_supervisor_api.pending()','d2661b7b6b68ac4563377d2336b5e295724a5c5b0045b5c52abbf02414fc253f'),
        ('forge_workspace_supervisor_api.bind_pod(uuid,uuid,uuid)','6c198993746c574131e8991d71aad2e210afdf07da675c21e1eef01c97f54613'),
        ('forge_workspace_supervisor_api.record_stop(uuid,uuid,uuid,jsonb)','227800a22a5c91d787360e9332d3218cb6936d5a79c5142dd00986e5063c4269')) v(signature,body_digest)
    LOOP
        IF NOT EXISTS(SELECT FROM pg_proc p WHERE oid=f.signature::regprocedure AND proowner='forge_agent_owner'::regrole
            AND prosecdef AND proconfig=ARRAY['search_path=pg_catalog, pg_temp']
            AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')=f.body_digest
            AND has_function_privilege(role_id,p.oid,'EXECUTE')
            AND NOT EXISTS(SELECT FROM aclexplode(p.proacl) a WHERE a.grantee NOT IN(p.proowner,role_id)
               OR a.grantee=role_id AND a.is_grantable)) THEN
            RAISE EXCEPTION 'workspace supervisor capability drift: %',f.signature;
        END IF;
    END LOOP;
END; $verify$;
