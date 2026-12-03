\getenv reader_password FORGE_READER_PASSWORD
\getenv writer_password FORGE_WRITER_PASSWORD
\getenv access_owner FORGE_ACCESS_OWNER
SET LOCAL password_encryption = 'scram-sha-256';
SET LOCAL log_statement = 'none';
SET LOCAL log_min_error_statement = 'panic';

SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('forge_mcp_k3s_access'));
SELECT NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_roles
    WHERE rolname IN ('forge_mcp_k3s_reader', 'forge_mcp_k3s_writer')
      AND pg_catalog.shobj_description(oid, 'pg_authid') IS DISTINCT FROM :'access_owner'
) AS can_provision \gset
\if :can_provision
\else
SELECT 1 / 0 AS role_owned_by_another_release;
\endif

SELECT 'CREATE ROLE forge_mcp_k3s_reader' WHERE NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = 'forge_mcp_k3s_reader'
) \gexec
SELECT 'CREATE ROLE forge_mcp_k3s_writer' WHERE NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = 'forge_mcp_k3s_writer'
) \gexec

COMMENT ON ROLE forge_mcp_k3s_reader IS :'access_owner';
COMMENT ON ROLE forge_mcp_k3s_writer IS :'access_owner';

ALTER ROLE forge_mcp_k3s_reader LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD :'reader_password';
ALTER ROLE forge_mcp_k3s_writer LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 2 PASSWORD :'writer_password';

CREATE SCHEMA IF NOT EXISTS mcp_api AUTHORIZATION forge_mcp_k3s_writer;
DO $check$
BEGIN
  IF (SELECT pg_catalog.pg_get_userbyid(nspowner) FROM pg_catalog.pg_namespace WHERE nspname = 'mcp_api') <> 'forge_mcp_k3s_writer' THEN
    RAISE EXCEPTION 'mcp_api already has a different owner';
  END IF;
END
$check$;
REVOKE ALL ON SCHEMA mcp_api FROM PUBLIC;
GRANT USAGE ON SCHEMA mcp_api TO forge_mcp_k3s_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA mcp_api TO forge_mcp_k3s_reader;
ALTER DEFAULT PRIVILEGES FOR ROLE forge_mcp_k3s_writer IN SCHEMA mcp_api GRANT SELECT ON TABLES TO forge_mcp_k3s_reader;
