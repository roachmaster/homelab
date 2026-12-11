-- Both compatibility and current claim routes retain scoped, pinned authority.
DO $verify$
DECLARE p record; f pg_proc%ROWTYPE;
BEGIN
    IF NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=69) THEN RETURN; END IF;
    FOR p IN SELECT * FROM (VALUES
        ('forge_agent.external_merge_base_confirmed(forge_external_workflow.actions)','f0d11e7d6a476e9a5f0bd369d56ebd1dd820acc9e6cc89b9a729759edbade30c',false),
        ('forge_agent.native_merge_base_confirmed(forge_agent.coding_workflow_actions)','36da54a9cddb34bac4354af32095c7fcd1d3290f1c2de2904681d350a0f77f29',false),
        ('forge_agent.main_merge_admissible(text,text,text,uuid,uuid,boolean)','e237a6b29fc8a0bb8e4bcff1021cda8c92a0f94aaab4fb55211e878255a46721',false),
        ('forge_agent.main_merge_admissible(text,text,text,uuid,uuid)','2922d74698baca84a40cbf83ae8ee0b4e8e8a1373979efce3cc11d1cd9b9bf75',false),
        ('forge_coding_reconciler_api.merge_observed_base(uuid,uuid,text)','a3c62d141e0baa6236aafa155eeb987bf7c704a878ffcc834bd204ca24bd845b',true),
        ('forge_coding_reconciler_api.merge_claim_v2(text)','94650662ce2fc8e771e8eecf28f5e9b43fca60f817072b46d2ced3a3c7c01b23',true),
        ('forge_coding_reconciler_api.external_delivery_claim_v2(text,text)','da5cd4bf91549916c3236dbb895fac5586c141bedf8838f3b3caea4db0519813',true)
    ) AS expected(signature,digest,definer) LOOP
        SELECT * INTO STRICT f FROM pg_proc WHERE oid=p.signature::regprocedure;
        IF f.proowner<>'forge_agent_owner'::regrole OR f.prosecdef<>p.definer
           OR f.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp']
           OR (encode(sha256(convert_to(f.prosrc,'UTF8')),'hex')<>CASE WHEN p.signature='forge_agent.main_merge_admissible(text,text,text,uuid,uuid,boolean)'
                AND EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=70) THEN 'ad3bc07b2cf0f4a501fa76b5fef4d16d125d10922f6ec1559e90e314c3f74cfd' ELSE p.digest END)
           OR has_function_privilege('forge_coding_reconciler',f.oid,'EXECUTE')<>p.definer
           OR EXISTS (SELECT FROM aclexplode(coalesce(f.proacl,acldefault('f',f.proowner))) a
                       WHERE a.grantee<>f.proowner AND
                            (a.grantee<>'forge_coding_reconciler'::regrole OR NOT p.definer OR a.is_grantable)) THEN
            RAISE EXCEPTION 'Fenced merge recovery authority drift for %',p.signature;
        END IF;
    END LOOP;
    IF EXISTS (SELECT FROM pg_class c, LATERAL aclexplode(coalesce(c.relacl,acldefault('r',c.relowner))) a
                WHERE c.oid='forge_agent.main_merge_observations'::regclass
                AND (c.relowner<>'forge_agent_owner'::regrole OR a.grantee<>c.relowner)) THEN
        RAISE EXCEPTION 'Main observation storage privilege drift';
    END IF;
END;
$verify$;
\ir verify-expired-merge-observation.sql
