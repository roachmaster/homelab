-- Validate each successor before normalizing the M28 trigger inventory.
DO $verify$
DECLARE expected record; digest text;
BEGIN
    FOR expected IN SELECT * FROM (VALUES
        (63,'workspace_main_target','capture_workspace_main_target','AFTER',true,
         '3589a81424a44c8a64a9dcaf3f190d23151ce449a0d931d44b3348f5d43671e2'),
        (81,'post_merge_root_trace','post_merge_root_trace','BEFORE',false,
         '37b5b0f3a4af8119e5a669c841b93cef6bdb4d34e80322966c9d5a79d83ed1c4')) AS spec(version,name,helper,timing,definer,body)
    LOOP
        IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations m WHERE m.version=expected.version) THEN CONTINUE; END IF;
        IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations m WHERE (m.version,m.name)=(expected.version,expected.name)) THEN
            RAISE EXCEPTION 'Unexpected migration name at version %',expected.version;
        END IF;
        digest:=expected.body;
        IF expected.version=63 AND EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=64) THEN
            IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=64 AND name='workspace_merge_wakeups') THEN
                RAISE EXCEPTION 'Unexpected workspace wakeup migration name';
            END IF;
            digest:='0082dc8aa71e2bd23d4125b44866e4e2ad0d7ab6e221bbfe3d42e54ac458c014';
        END IF;
        IF NOT EXISTS(
            SELECT FROM pg_trigger t JOIN pg_proc p ON p.oid=t.tgfoid
            WHERE t.tgrelid='forge_agent.post_merge_verifications'::regclass
              AND t.tgname=expected.helper AND NOT t.tgisinternal AND t.tgenabled='O'
              AND pg_get_triggerdef(t.oid,false)=format(
                  'CREATE TRIGGER %I %s INSERT ON forge_agent.post_merge_verifications FOR EACH ROW EXECUTE FUNCTION forge_agent.%I()',
                  expected.helper,expected.timing,expected.helper)
              AND p.oid=to_regprocedure(format('forge_agent.%I()',expected.helper))
              AND p.proowner='forge_agent_owner'::regrole AND p.prosecdef=expected.definer
              AND p.prorettype='trigger'::regtype AND p.provolatile='v'
              AND p.prolang=(SELECT oid FROM pg_language WHERE lanname='plpgsql')
              AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp']
              AND ARRAY(SELECT unnest(p.proacl)::text)=ARRAY['forge_agent_owner=X/forge_agent_owner']
              AND encode(sha256(convert_to(p.prosrc,'UTF8')),'hex')=digest
        ) THEN RAISE EXCEPTION 'Post-merge trace trigger or function drift: %',expected.helper; END IF;
    END LOOP;
END; $verify$;
