-- Runtime readiness is opened by the committed migration ledger. Future
-- contract migrations append their minimum client ABI in the same transaction.
CREATE SCHEMA forge_schema_api;
REVOKE ALL ON SCHEMA forge_schema_api FROM PUBLIC;
CREATE TABLE forge_schema_api.binary_contracts (
    migration integer PRIMARY KEY REFERENCES forge_agent.schema_migrations(version) DEFERRABLE INITIALLY DEFERRED,
    minimum_abi integer NOT NULL CHECK(minimum_abi>0)
);
INSERT INTO forge_schema_api.binary_contracts VALUES(73,1);
REVOKE ALL ON forge_schema_api.binary_contracts FROM PUBLIC;
DO $roles$ BEGIN
    IF EXISTS(SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_schema_api.binary_contracts FROM muse_events;
    END IF;
END; $roles$;

CREATE FUNCTION forge_schema_api.admit(required_migration integer, binary_abi integer)
RETURNS text LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE abi_floor integer;
BEGIN
    IF required_migration IS NULL OR required_migration<1 OR binary_abi IS NULL OR binary_abi<1 THEN
        RAISE EXCEPTION 'Invalid binary schema requirement' USING ERRCODE='22023';
    END IF;
    IF NOT pg_try_advisory_xact_lock_shared(20261111,1) THEN RETURN 'migrating'; END IF;
    IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=required_migration) THEN
        RETURN 'migration_required';
    END IF;
    SELECT max(c.minimum_abi) INTO abi_floor FROM forge_schema_api.binary_contracts c
      JOIN forge_agent.schema_migrations m ON m.version=c.migration;
    IF abi_floor IS NULL OR binary_abi<abi_floor THEN RETURN 'forward_repair'; END IF;
    RETURN 'ready';
END; $fn$;
REVOKE ALL ON FUNCTION forge_schema_api.admit(integer,integer) FROM PUBLIC;
GRANT USAGE ON SCHEMA forge_schema_api TO forge_agent,forge_coding_worker,forge_coding_reconciler,forge_gpu_worker,forge_event_relay,forge_pg_proxy,muse_proxy_writer;
GRANT EXECUTE ON FUNCTION forge_schema_api.admit(integer,integer) TO forge_agent,forge_coding_worker,forge_coding_reconciler,forge_gpu_worker,forge_event_relay,forge_pg_proxy,muse_proxy_writer;
