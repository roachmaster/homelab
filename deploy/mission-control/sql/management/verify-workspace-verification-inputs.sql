DO $verify$ DECLARE f oid; helper record; BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=80) THEN RETURN; END IF;
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=80 AND name='workspace_verification_inputs') THEN
        RAISE EXCEPTION 'Unexpected workspace verification input migration name';
    END IF;
    f:='forge_workspace_supervisor_api.record_prepared(uuid,uuid,uuid,jsonb)'::regprocedure;
    FOR helper IN SELECT * FROM (VALUES
        ('forge_agent.workspace_input_state(jsonb,uuid,jsonb)','i','02c7463f02e89d3a0167de914cb7b0112ef91fa922ed6721872cd5258df121dc'),
        ('forge_agent.queue_stopped_workspace_input()','v','e8744f814a53e3227b34dddad800802afc27e44f83582e0330551e903736eb71')) AS helpers(signature,volatility,digest)
    LOOP
        IF NOT EXISTS(SELECT FROM pg_proc p WHERE p.oid=helper.signature::regprocedure
            AND p.proowner='forge_agent_owner'::regrole AND NOT p.prosecdef AND p.provolatile::text=helper.volatility
            AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp']
            AND encode(sha256(convert_to(p.prosrc,'UTF8')),'hex')=helper.digest
            AND NOT EXISTS(SELECT FROM aclexplode(coalesce(p.proacl,acldefault('f',p.proowner))) a WHERE a.grantee<>p.proowner)) THEN
            RAISE EXCEPTION 'workspace verification helper drift: %',helper.signature;
        END IF;
    END LOOP;
    IF NOT EXISTS(SELECT FROM pg_trigger t WHERE t.tgname='queue_stopped_workspace_input' AND NOT t.tgisinternal
        AND t.tgrelid='forge_agent.workspace_job_orders'::regclass AND t.tgfoid='forge_agent.queue_stopped_workspace_input()'::regprocedure
        AND t.tgenabled='O' AND pg_get_triggerdef(t.oid,false) =
            'CREATE TRIGGER queue_stopped_workspace_input AFTER UPDATE OF stopped_observation ON forge_agent.workspace_job_orders FOR EACH ROW ' ||
            $when$WHEN (((old.stopped_observation IS NULL) AND ((new.stopped_observation #>> '{outcome,status}'::text[]) = 'prepared'::text))) $when$ ||
            'EXECUTE FUNCTION forge_agent.queue_stopped_workspace_input()') THEN
        RAISE EXCEPTION 'workspace verification trigger drift';
    END IF;
    IF NOT EXISTS(SELECT FROM pg_proc p WHERE p.oid=f AND p.proowner='forge_agent_owner'::regrole
        AND p.prosecdef AND p.provolatile='v' AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp']
        AND encode(sha256(convert_to(p.prosrc,'UTF8')),'hex')='976ebe7a9ea5959a78968f7e24adee3fd779b1023aee82cd423c4150000a6bc4'
        AND ARRAY(SELECT entry::text FROM unnest(p.proacl) entry ORDER BY entry::text)=
            ARRAY['forge_agent_owner=X/forge_agent_owner','forge_workspace_supervisor=X/forge_agent_owner']) OR
       NOT EXISTS(SELECT FROM pg_class t WHERE t.oid='forge_agent.workspace_verification_inputs'::regclass
           AND t.relowner='forge_agent_owner'::regrole AND NOT EXISTS
           (SELECT FROM aclexplode(coalesce(t.relacl,acldefault('r',t.relowner))) a WHERE a.grantee<>t.relowner) AND NOT EXISTS
           (SELECT FROM pg_attribute col CROSS JOIN LATERAL aclexplode(col.attacl) a
            WHERE col.attrelid=t.oid AND a.grantee<>t.relowner)) THEN
        RAISE EXCEPTION 'workspace verification input capability drift';
    END IF;
END; $verify$;
