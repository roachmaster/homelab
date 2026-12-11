-- Migration 0086: Close the direct-SQL sub_events artifact-entitlement bypass at the database layer.
--
-- Migration 0083 grants runtime writer roles INSERT on forge_kernel.sub_events with a
-- permissive policy checking visibility of the target orchestration alone, and migration 0085
-- enforces SELECT RLS on forge_kernel.artifacts via sub_events JOIN orchestrations. Without a
-- DB-level entitlement guard on sub_events INSERT, a direct SQL writer bypassing PgKernelStore
-- could attach an unentitled artifact's sha256 to its own visible orchestration and then read
-- the artifact bytes through migration 0085's SELECT policy.
--
-- Enforcement mechanism:
--   1. Private transaction-scoped proof ledger (`forge_kernel.artifact_tx_proofs`), owned by
--      `forge_agent_owner` with zero PUBLIC or runtime-role privileges.
--   2. BEFORE INSERT trigger `artifacts_record_insert_proof` on `forge_kernel.artifacts` that
--      validates `sha256 = encode(sha256(body), 'hex')` BEFORE `ON CONFLICT (sha256) DO NOTHING`
--      resolution (blocking decoy-byte bypasses while supporting content-addressed deduplication)
--      and records `(pg_current_xact_id(), owner, boundary, sha256)` in `artifact_tx_proofs`.
--   3. RESTRICTIVE INSERT RLS policy `sub_events_artifact_entitlement` on `forge_kernel.sub_events`
--      calling SECURITY DEFINER `forge_kernel._sub_event_artifact_entitled(artifact_sha256)`
--      (owned by `forge_agent_owner`, avoiding self-referential RLS recursion on `sub_events`).
--
-- Migrations 0083, 0084, and 0085 remain untouched.

CREATE TABLE forge_kernel.artifact_tx_proofs (
    xact_id             xid8 NOT NULL,
    owner_id            text NOT NULL
                        CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(owner_id) <> ''),
    visibility_boundary text NOT NULL
                        CHECK (visibility_boundary IN ('internal', 'external')),
    sha256              text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    PRIMARY KEY (xact_id, owner_id, visibility_boundary, sha256)
);

REVOKE ALL ON TABLE forge_kernel.artifact_tx_proofs FROM PUBLIC;

DO $acl$
BEGIN
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'muse_events') THEN
        REVOKE ALL ON TABLE forge_kernel.artifact_tx_proofs FROM muse_events;
    END IF;
END;
$acl$;

CREATE OR REPLACE FUNCTION forge_kernel._record_artifact_insert_proof()
 RETURNS trigger
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_owner    text;
    v_boundary text;
BEGIN
    IF NEW.body IS NULL
       OR NEW.byte_len IS NULL
       OR pg_catalog.octet_length(NEW.body) <> NEW.byte_len
       OR NEW.sha256 IS DISTINCT FROM pg_catalog.encode(pg_catalog.sha256(NEW.body), 'hex') THEN
        RAISE EXCEPTION 'artifact sha256 does not match supplied body digest'
            USING ERRCODE = '22023';
    END IF;

    v_owner := pg_catalog.current_setting('forge.kernel_owner', true);
    v_boundary := pg_catalog.current_setting('forge.kernel_boundary', true);
    IF v_owner IS NOT NULL
       AND pg_catalog.btrim(v_owner) <> ''
       AND v_boundary IN ('internal', 'external') THEN
        DELETE FROM forge_kernel.artifact_tx_proofs
         WHERE ctid IN (
             SELECT ctid
               FROM forge_kernel.artifact_tx_proofs
              WHERE xact_id < pg_catalog.pg_snapshot_xmin(pg_catalog.pg_current_snapshot())
              LIMIT 32
                FOR UPDATE SKIP LOCKED
         );
        INSERT INTO forge_kernel.artifact_tx_proofs (
            xact_id, owner_id, visibility_boundary, sha256
        ) VALUES (
            pg_catalog.pg_current_xact_id(), v_owner, v_boundary, NEW.sha256
        ) ON CONFLICT DO NOTHING;
    END IF;

    RETURN NEW;
END;
$fn$;

REVOKE ALL ON FUNCTION forge_kernel._record_artifact_insert_proof() FROM PUBLIC;

DROP TRIGGER IF EXISTS artifacts_record_insert_proof ON forge_kernel.artifacts;
CREATE TRIGGER artifacts_record_insert_proof
    BEFORE INSERT ON forge_kernel.artifacts
    FOR EACH ROW
    EXECUTE FUNCTION forge_kernel._record_artifact_insert_proof();

CREATE OR REPLACE FUNCTION forge_kernel._sub_event_artifact_entitled(p_sha256 text)
 RETURNS boolean
 LANGUAGE plpgsql
 VOLATILE
 SECURITY DEFINER
 SET search_path = pg_catalog, pg_temp
AS $fn$
DECLARE
    v_owner    text;
    v_boundary text;
    v_xid      xid8;
BEGIN
    IF p_sha256 IS NULL THEN
        RETURN true;
    END IF;

    v_owner := pg_catalog.current_setting('forge.kernel_owner', true);
    v_boundary := pg_catalog.current_setting('forge.kernel_boundary', true);
    IF v_owner IS NULL
       OR pg_catalog.btrim(v_owner) = ''
       OR v_boundary NOT IN ('internal', 'external') THEN
        RETURN false;
    END IF;

    v_xid := pg_catalog.pg_current_xact_id_if_assigned();
    IF v_xid IS NOT NULL AND EXISTS (
        SELECT 1
          FROM forge_kernel.artifact_tx_proofs p
         WHERE p.xact_id = v_xid
           AND p.owner_id = v_owner
           AND p.visibility_boundary = v_boundary
           AND p.sha256 = p_sha256
    ) THEN
        RETURN true;
    END IF;

    RETURN EXISTS (
        SELECT 1
          FROM forge_kernel.sub_events se
          JOIN forge_kernel.orchestrations o
            ON o.correlation_id = se.correlation_id
         WHERE se.artifact_sha256 = p_sha256
           AND o.owner_id = v_owner
           AND (
               v_boundary = 'internal'
               OR o.visibility_boundary = 'external'
           )
    );
END;
$fn$;

REVOKE ALL ON FUNCTION forge_kernel._sub_event_artifact_entitled(text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_kernel._sub_event_artifact_entitled(text)
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;

DROP POLICY IF EXISTS sub_events_artifact_entitlement ON forge_kernel.sub_events;
CREATE POLICY sub_events_artifact_entitlement ON forge_kernel.sub_events
    AS RESTRICTIVE
    FOR INSERT
    WITH CHECK (
        artifact_sha256 IS NULL
        OR forge_kernel._sub_event_artifact_entitled(artifact_sha256)
    );
