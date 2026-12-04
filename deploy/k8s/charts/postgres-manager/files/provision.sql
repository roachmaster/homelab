\getenv manager_password MANAGER_PASSWORD
BEGIN;
SET LOCAL password_encryption = 'scram-sha-256';
SELECT pg_advisory_xact_lock(20261202, 8443);
DO $forge$
BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'forge_pg_manager') THEN
    CREATE ROLE forge_pg_manager LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
  END IF;
END
$forge$;
ALTER ROLE forge_pg_manager LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD :'manager_password';
GRANT forge_agent_owner TO forge_pg_manager;
COMMIT;
