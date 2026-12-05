DO $verify$
DECLARE f record;
BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=78) THEN RETURN; END IF;
    IF NOT EXISTS (SELECT FROM pg_class t WHERE t.oid='forge_agent.release_build_orders'::regclass
        AND t.relowner='forge_agent_owner'::regrole AND NOT EXISTS (
            SELECT FROM aclexplode(coalesce(t.relacl,acldefault('r',t.relowner))) a WHERE a.grantee<>t.relowner)
        AND NOT EXISTS (SELECT FROM pg_attribute col, LATERAL aclexplode(col.attacl) a
            WHERE col.attrelid=t.oid AND a.grantee<>t.relowner)) THEN
        RAISE EXCEPTION 'Release build order table privilege drift';
    END IF;
    FOR f IN SELECT * FROM (VALUES
        ('forge_coding_reconciler_api.observe_release_distribution(text,text,text,text,text)','441e3f432b1cc87b953736ebd9823145debf829fe500b20fa1cb6fb5d6838af2'),
        ('forge_coding_reconciler_api.observe_promoted_build(text,text,text)','e59c88db2b3039957d0a6548424d86a73f271b598ff2c2768c19d5fe4a41201c')
    ) v(signature,digest) LOOP
        IF NOT EXISTS(SELECT FROM pg_proc p WHERE oid=f.signature::regprocedure AND proowner='forge_agent_owner'::regrole
            AND prosecdef AND provolatile='v' AND proconfig=ARRAY['search_path=pg_catalog, pg_temp']
            AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')=f.digest
            AND has_function_privilege('forge_coding_reconciler',p.oid,'EXECUTE')
            AND NOT EXISTS (SELECT FROM aclexplode(coalesce(p.proacl,acldefault('f',p.proowner))) a
                WHERE a.grantee NOT IN(p.proowner,'forge_coding_reconciler'::regrole)
                   OR (a.grantee<>p.proowner AND a.is_grantable))) THEN
            RAISE EXCEPTION 'Release build observer function drift: %',f.signature;
        END IF;
    END LOOP;
END; $verify$;
