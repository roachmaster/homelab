-- Both compatibility and current claim routes retain scoped, pinned authority.
DO $verify$
DECLARE p record; f pg_proc%ROWTYPE;
BEGIN
    IF NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=70) THEN RETURN; END IF;
    FOR p IN SELECT * FROM (VALUES
        ('forge_agent.expired_merge_due(forge_external_workflow.actions)','3c297f40dcf802a295cf787a3b37e1151fd95322e63a0f1789d5402aea836f1f',false),
        ('forge_coding_reconciler_api.external_delivery_claim_v3(text,text)','68994b98c883bcb548ce303cf8c410dfb75ddde67a0f264fc206001298c0c50e',true),
        ('forge_coding_reconciler_api.external_observation_renew(uuid,integer,uuid)','620c1fa9aeea193c93f6bfb8d7f8fbf6f440def670da9a7f0f9c7ee9ce94609c',true),
        ('forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb)','7bee32bd98cfff7a8b73910c137d3da236f972a11fecd88d7dbdda4f258f923e',true)
        ,('forge_coding_reconciler_api.agent_branch_reconcilable_reservations(integer)','c387981bbc1e7b1d9283896b48420194c959a1c23063c37eb27b8d54b6618ba1',true)
    ) AS expected(signature,digest,definer) LOOP
        IF p.signature='forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb)'
           AND EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=95) THEN
            CONTINUE;
        END IF;
        SELECT * INTO STRICT f FROM pg_proc WHERE oid=p.signature::regprocedure;
        IF f.proowner<>'forge_agent_owner'::regrole OR f.prosecdef<>p.definer
           OR f.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp']
           OR encode(sha256(convert_to(f.prosrc,'UTF8')),'hex')<>p.digest
           OR has_function_privilege('forge_coding_reconciler',f.oid,'EXECUTE')<>p.definer
           OR EXISTS (SELECT FROM aclexplode(coalesce(f.proacl,acldefault('f',f.proowner))) a
                       WHERE a.grantee<>f.proowner AND
                            (a.grantee<>'forge_coding_reconciler'::regrole OR NOT p.definer OR a.is_grantable)) THEN
            RAISE EXCEPTION 'Expired merge observation authority drift for %',p.signature;
        END IF;
    END LOOP;
    IF EXISTS (SELECT FROM pg_class c, LATERAL aclexplode(coalesce(c.relacl,acldefault('r',c.relowner))) a
                WHERE c.oid='forge_agent.expired_merge_observations'::regclass
                AND (c.relowner<>'forge_agent_owner'::regrole OR a.grantee<>c.relowner)) THEN
        RAISE EXCEPTION 'Expired observation storage privilege drift';
    END IF;
END;
$verify$;
\ir verify-external-observation-checkpoint-disambiguation.sql
