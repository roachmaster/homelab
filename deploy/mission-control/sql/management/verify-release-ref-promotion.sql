DO $verify$
DECLARE f record;
BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=79) THEN RETURN; END IF;
    IF EXISTS (SELECT FROM pg_class t
        WHERE t.oid IN ('forge_agent.release_ref_grants'::regclass,'forge_agent.release_ref_attempts'::regclass,'forge_agent.release_ref_presence'::regclass)
          AND (t.relowner<>'forge_agent_owner'::regrole OR EXISTS(
              SELECT FROM aclexplode(coalesce(t.relacl,acldefault('r',t.relowner))) a WHERE a.grantee<>t.relowner)
          OR EXISTS(SELECT FROM pg_attribute col,LATERAL aclexplode(col.attacl) a
              WHERE col.attrelid=t.oid AND a.grantee<>t.relowner))) THEN
        RAISE EXCEPTION 'Release promotion table privilege drift';
    END IF;
    IF NOT EXISTS (SELECT FROM pg_proc p WHERE p.oid='forge_agent.eligible_release_refs(text,text,text)'::regprocedure
        AND p.proowner='forge_agent_owner'::regrole AND p.prosecdef AND p.provolatile='s'
        AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp'] AND encode(sha256(convert_to(p.prosrc,'UTF8')),'hex')='959879ab6dd6ad66787944c6a2e99e62b793ca39b02e01bfbe4a44c5f169472d'
        AND NOT EXISTS(SELECT FROM aclexplode(coalesce(p.proacl,acldefault('f',p.proowner))) a WHERE a.grantee<>p.proowner)) THEN
        RAISE EXCEPTION 'Release source eligibility predicate drift';
    END IF;
    FOR f IN SELECT * FROM (VALUES
        ('forge_coding_reconciler_api.observe_release_work(text,text,text,text,text)','c09968525d5faed053a979f939a79558b423a6e7e8936da94a3f85e583a754ae','v'),
        ('forge_coding_reconciler_api.next_release_ref(text,text)','f53e61915c596c6c7722a23fc2906398b64a05557e2116daabb93b5bd54cad32','s'),
        ('forge_coding_reconciler_api.claim_release_ref(text,text,text,text,text,uuid)','9ca9dd21cee6b7a56ea8eb789d26ee31081678f1c79b73d5f3b29c15e6294880','v'),
        ('forge_coding_reconciler_api.finish_release_ref(text,text,text,uuid,text,text)','db01e276af01f0ce8eecc6f213bf448bf0e329f5741b9b371a255d6b50ba0bec','v'),
        ('forge_coding_reconciler_api.reconcile_promoted_ref(text,text,text,boolean)','28e8180c180611272b333bb75148ff08df9c30d947d3b31eb53fe217b20aec1f','v')
    ) v(signature,digest,volatility) LOOP
        IF NOT EXISTS(SELECT FROM pg_proc p WHERE oid=f.signature::regprocedure AND proowner='forge_agent_owner'::regrole
            AND prosecdef AND provolatile=f.volatility::"char" AND proconfig=ARRAY['search_path=pg_catalog, pg_temp']
            AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')=f.digest
            AND has_function_privilege('forge_coding_reconciler',p.oid,'EXECUTE')
            AND NOT EXISTS (SELECT FROM aclexplode(coalesce(p.proacl,acldefault('f',p.proowner))) a
                WHERE a.grantee NOT IN(p.proowner,'forge_coding_reconciler'::regrole)
                   OR (a.grantee<>p.proowner AND a.is_grantable))) THEN
            RAISE EXCEPTION 'Release build observer function drift: %',f.signature;
        END IF;
    END LOOP;
END; $verify$;
