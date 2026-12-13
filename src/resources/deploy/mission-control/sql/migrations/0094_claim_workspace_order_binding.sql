-- Migration 0094: Immutable Claim -> Workspace-Order -> Writer Job UID Binding (`forge_kernel`, additive).
--
-- Design authority: Q13c prerequisite slice (Leonardo authorization 2026-12-13
-- on the 0089 gate standard; Q16 legacy drop bumps to 0095).
--
-- Audit of 0090/0091/0092:
--   - forge_kernel.work_items (0090/0091) clears lease_token/lease_expires_at on
--     stage advance and has no immutable claim_id, workspace_order_lease, or
--     writer_job_uid columns; work_items.metadata is mutable JSONB without
--     uniqueness, FK, or relational join indexes.
--   - forge_kernel.project_claim_sequences (0091) is a per-project monotonic
--     claim counter only.
--   - 0092 tables (principal_session_bindings, stage1_evidence_tx_proofs,
--     stage1_evidence_attestations) are scoped exclusively to Stage-1 verifier
--     session provenance and evidence attestations.
--   Therefore additive DDL in migration 0094 is required.
--
-- Guarantees:
--   1. Written atomically inside the existing claim transaction so every claimed
--      work item carries a durable, immutable join key:
--      claim_id <-> work_item_id <-> workspace_order_lease <-> writer_job_uid.
--   2. Lease release on stage advance (`work_items.lease_token = NULL`) never
--      erases the completion projection's join key (Q13c binding 1).
--   3. Strictly immutable: BEFORE UPDATE OR DELETE OR TRUNCATE trigger AND
--      least-privilege ACLs (SELECT + INSERT only for runtime roles; zero
--      UPDATE/DELETE/TRUNCATE).
--   4. M59 ACL & fail-closed RLS guard: ENABLE + FORCE ROW LEVEL SECURITY with
--      owner + visibility_boundary USING/WITH CHECK policy and explicit REVOKE
--      ALL from PUBLIC, muse_events, and homelab_mcp.
--
-- Additive migration only: migrations 0001..0093 remain byte-immutable.

SET LOCAL ROLE forge_agent_owner;

-- 1. Immutable claim -> workspace-order -> writer Job UID binding table.
CREATE TABLE forge_kernel.work_claim_workspace_bindings (
    claim_id              uuid PRIMARY KEY
                          CONSTRAINT work_claim_workspace_bindings_claim_id_check
                          CHECK (claim_id <> '00000000-0000-0000-0000-000000000000'::uuid),
    owner_id              text NOT NULL
                          CONSTRAINT work_claim_workspace_bindings_owner_id_check
                          CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                             AND pg_catalog.btrim(owner_id) <> ''),
    project_alias         text NOT NULL
                          CONSTRAINT work_claim_workspace_bindings_project_alias_check
                          CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary   text NOT NULL DEFAULT 'internal'
                          CONSTRAINT work_claim_workspace_bindings_visibility_boundary_check
                          CHECK (visibility_boundary IN ('internal', 'external')),
    work_item_id          uuid NOT NULL,
    claimed_by            text NOT NULL
                          CONSTRAINT work_claim_workspace_bindings_claimed_by_fkey
                          REFERENCES forge_kernel.principals (principal_id),
    workspace_order_lease uuid NOT NULL
                          CONSTRAINT work_claim_workspace_bindings_order_lease_check
                          CHECK (workspace_order_lease <> '00000000-0000-0000-0000-000000000000'::uuid),
    writer_job_uid        uuid NOT NULL
                          CONSTRAINT work_claim_workspace_bindings_writer_job_uid_check
                          CHECK (writer_job_uid <> '00000000-0000-0000-0000-000000000000'::uuid),
    claimed_at            timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    CONSTRAINT work_claim_workspace_bindings_work_item_fkey
        FOREIGN KEY (work_item_id, owner_id, project_alias)
        REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias),
    CONSTRAINT work_claim_workspace_bindings_order_lease_uidx
        UNIQUE (workspace_order_lease),
    CONSTRAINT work_claim_workspace_bindings_writer_job_uid_uidx
        UNIQUE (writer_job_uid)
);

ALTER TABLE forge_kernel.work_claim_workspace_bindings OWNER TO forge_agent_owner;

-- 2. Scoped lookup indexes for work-item history and completion-projection joins.
CREATE INDEX work_claim_workspace_bindings_work_item_idx
    ON forge_kernel.work_claim_workspace_bindings (owner_id, project_alias, work_item_id, claimed_at DESC);

CREATE INDEX work_claim_workspace_bindings_order_join_idx
    ON forge_kernel.work_claim_workspace_bindings (owner_id, project_alias, workspace_order_lease, writer_job_uid);

-- 3. Strict immutability trigger: bindings are append-only once written at claim time.
CREATE FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path = pg_catalog, pg_temp
AS $fn$
BEGIN
    RAISE EXCEPTION 'forge_kernel.work_claim_workspace_bindings is immutable; % is forbidden', TG_OP
        USING ERRCODE = '42501';
END;
$fn$;

ALTER FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation()
    OWNER TO forge_agent_owner;

CREATE TRIGGER work_claim_workspace_bindings_immutable_guard
    BEFORE UPDATE OR DELETE OR TRUNCATE ON forge_kernel.work_claim_workspace_bindings
    FOR EACH STATEMENT
    EXECUTE FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation();

-- 4. M59 ACL & fail-closed RLS guard (ENABLE + FORCE ROW LEVEL SECURITY).
ALTER TABLE forge_kernel.work_claim_workspace_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.work_claim_workspace_bindings FORCE ROW LEVEL SECURITY;

CREATE POLICY work_claim_workspace_bindings_boundary_isolation
    ON forge_kernel.work_claim_workspace_bindings
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND (
            pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
            OR (
                pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                AND visibility_boundary = 'external'
            )
        )
    );

REVOKE ALL ON TABLE forge_kernel.work_claim_workspace_bindings FROM PUBLIC;
REVOKE ALL ON FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation() FROM PUBLIC;

DO $acl$
DECLARE
    reader_role text;
BEGIN
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = reader_role) THEN
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON TABLE forge_kernel.work_claim_workspace_bindings FROM %I',
                reader_role
            );
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation() FROM %I',
                reader_role
            );
        END IF;
    END LOOP;
END;
$acl$;

-- Least-privilege runtime grants: append-only (SELECT + INSERT only; zero UPDATE/DELETE/TRUNCATE).
GRANT SELECT, INSERT ON TABLE forge_kernel.work_claim_workspace_bindings
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;

GRANT SELECT ON TABLE forge_kernel.work_claim_workspace_bindings
    TO forge_event_relay;
