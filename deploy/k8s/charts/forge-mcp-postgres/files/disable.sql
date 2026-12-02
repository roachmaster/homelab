\getenv access_owner FORGE_ACCESS_OWNER
SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('forge_mcp_k3s_access'));
SELECT pg_catalog.format('ALTER ROLE %I NOLOGIN PASSWORD NULL', rolname)
FROM pg_catalog.pg_roles
WHERE rolname IN ('forge_mcp_k3s_reader', 'forge_mcp_k3s_writer')
  AND pg_catalog.shobj_description(oid, 'pg_authid') = :'access_owner'
\gexec
