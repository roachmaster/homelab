DO $verify$ BEGIN
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=73) THEN RETURN; END IF;
    IF (
      NOT EXISTS(SELECT FROM pg_proc p WHERE oid='forge_schema_api.admit(integer,integer)'::regprocedure
         AND proowner='forge_agent_owner'::regrole AND prosecdef AND proconfig=ARRAY['search_path=pg_catalog, pg_temp']
         AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')='8e89e9d44687b70dd556d497d8b568c86fc8e353dc990a2277873016f58a2564'
         AND (SELECT array_agg(grantee ORDER BY grantee) FROM aclexplode(p.proacl) WHERE privilege_type='EXECUTE')=
             (SELECT array_agg(role::regrole::oid ORDER BY role::regrole::oid) FROM unnest(ARRAY['forge_agent_owner','forge_agent','forge_coding_worker','forge_coding_reconciler','forge_gpu_worker','forge_event_relay','forge_pg_proxy','muse_proxy_writer'] || CASE WHEN EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=74) THEN ARRAY['forge_workspace_supervisor'] ELSE ARRAY[]::text[] END) r(role))
         AND NOT EXISTS(SELECT FROM aclexplode(p.proacl) WHERE grantee<>p.proowner AND is_grantable))
      OR EXISTS(SELECT FROM pg_class c, LATERAL aclexplode(coalesce(c.relacl,acldefault('r',c.relowner))) a
          WHERE c.oid='forge_schema_api.binary_contracts'::regclass AND (c.relowner<>'forge_agent_owner'::regrole OR a.grantee<>c.relowner))
      OR NOT EXISTS(SELECT FROM forge_schema_api.binary_contracts WHERE (migration,minimum_abi)=(73,1))
    ) THEN RAISE EXCEPTION 'Unexpected runtime schema admission capability'; END IF;
END; $verify$;
