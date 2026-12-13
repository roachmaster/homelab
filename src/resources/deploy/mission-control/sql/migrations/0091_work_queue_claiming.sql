-- Migration 0091: Mechanical WorkState Queue & Claiming Schema (`forge_kernel`, additive).
--
-- Design authority: Q15 v2 (Leonardo authorization 2026-12-13) on top of
-- migration 0090's LOCKED closed 7-state WorkState enum ('queued','in_progress',
-- 'stage1_verify','stage2_main','stage3_rc','stage4_qa','done').
--
-- Adds:
--   1. forge_kernel.project_claim_sequences (per-project monotonic claim_seq
--      counter enabling O(1) virtual-round aging in pure SQL without row-rewrite
--      sweeps: dynamic_rank = base_rank - (GREATEST(0, current_claim_seq -
--      enqueued_at_claim_seq) / 3)).
--   2. Additive queue-claiming & touched-files columns + constraints on
--      forge_kernel.work_items (base_rank, enqueued_at_claim_seq,
--      required_capability, claimed_by, claimed_at, lease_token,
--      lease_expires_at, touched_files, intake_kind, idempotency_key, version).
--   3. Partial claimable index on forge_kernel.work_items for work_state = 'queued',
--      GIN index on touched_files for intake overlap auto-dependencies, partial
--      idempotency unique index, and partial in_progress lease index.
--   4. M59 ACL & RLS guard: ENABLE + FORCE ROW LEVEL SECURITY with owner +
--      visibility_boundary isolation policy and explicit REVOKE ALL from
--      PUBLIC, muse_events, and homelab_mcp.
--
-- Additive migration only: migrations 0001..0090 remain byte-immutable.

-- 1. Per-project monotonic claim counter for virtual-round aging.
CREATE TABLE forge_kernel.project_claim_sequences (
    owner_id            text NOT NULL
                        CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                           AND pg_catalog.btrim(owner_id) <> ''),
    project_alias       text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    visibility_boundary text NOT NULL DEFAULT 'internal'
                        CHECK (visibility_boundary IN ('internal', 'external')),
    claim_seq           bigint NOT NULL DEFAULT 0
                        CONSTRAINT project_claim_sequences_claim_seq_check
                        CHECK (claim_seq >= 0),
    updated_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    PRIMARY KEY (owner_id, project_alias)
);

-- 2. Additive queue-claiming, capability, lease, and touched_files columns on work_items.
ALTER TABLE forge_kernel.work_items
    ADD COLUMN base_rank integer NOT NULL DEFAULT 100
        CONSTRAINT work_items_base_rank_check
        CHECK (base_rank BETWEEN -1000000 AND 1000000),
    ADD COLUMN enqueued_at_claim_seq bigint NOT NULL DEFAULT 0
        CONSTRAINT work_items_enqueued_at_claim_seq_check
        CHECK (enqueued_at_claim_seq >= 0),
    ADD COLUMN required_capability text NOT NULL DEFAULT 'coding.task.execute'
        CONSTRAINT work_items_required_capability_check
        CHECK (required_capability ~ '^[a-z][a-z0-9_.:/-]{1,95}$'),
    ADD COLUMN claimed_by text
        CONSTRAINT work_items_claimed_by_fkey
        REFERENCES forge_kernel.principals (principal_id),
    ADD COLUMN claimed_at timestamptz,
    ADD COLUMN lease_token uuid,
    ADD COLUMN lease_expires_at timestamptz,
    ADD COLUMN touched_files text[] NOT NULL DEFAULT ARRAY[]::text[]
        CONSTRAINT work_items_touched_files_shape_check
        CHECK (
            pg_catalog.cardinality(touched_files) = 0
            OR (
                pg_catalog.array_ndims(touched_files) = 1
                AND pg_catalog.cardinality(touched_files) <= 512
            )
        ),
    ADD COLUMN intake_kind text
        CONSTRAINT work_items_intake_kind_check
        CHECK (intake_kind IS NULL OR intake_kind IN (
            'work.backlog.enqueue@1',
            'drive.packet.settle@1'
        )),
    ADD COLUMN idempotency_key text
        CONSTRAINT work_items_idempotency_key_check
        CHECK (idempotency_key IS NULL OR idempotency_key ~ '^[A-Za-z0-9_.:/-]{1,128}$'),
    ADD COLUMN version bigint NOT NULL DEFAULT 1
        CONSTRAINT work_items_version_check
        CHECK (version >= 1),
    ADD CONSTRAINT work_items_claim_fields_paired_check
        CHECK (
            (claimed_by IS NULL) = (claimed_at IS NULL)
            AND (lease_token IS NULL) = (lease_expires_at IS NULL)
            AND (lease_token IS NULL OR claimed_by IS NOT NULL)
        ),
    ADD CONSTRAINT work_items_claim_lease_interval_check
        CHECK (
            lease_expires_at IS NULL
            OR claimed_at IS NULL
            OR lease_expires_at >= claimed_at
        ),
    ADD CONSTRAINT work_items_queued_unclaimed_check
        CHECK (
            work_state <> 'queued'
            OR (
                claimed_by IS NULL
                AND claimed_at IS NULL
                AND lease_token IS NULL
                AND lease_expires_at IS NULL
            )
        );

-- 3. Partial claimable index for queued items, GIN touched_files overlap index,
--    intake idempotency unique index, and active lease index.
CREATE INDEX work_items_queued_claimable_idx
    ON forge_kernel.work_items (
        owner_id,
        project_alias,
        required_capability,
        base_rank ASC,
        enqueued_at_claim_seq ASC,
        created_at ASC,
        work_item_id ASC
    )
    WHERE work_state = 'queued';

CREATE INDEX work_items_touched_files_gin_idx
    ON forge_kernel.work_items USING gin (touched_files)
    WHERE touched_files <> ARRAY[]::text[];

CREATE UNIQUE INDEX work_items_owner_project_idempotency_uidx
    ON forge_kernel.work_items (owner_id, project_alias, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE INDEX work_items_in_progress_lease_idx
    ON forge_kernel.work_items (owner_id, project_alias, lease_expires_at, work_item_id)
    WHERE work_state = 'in_progress' AND lease_expires_at IS NOT NULL;

-- 4. M59 ACL & Fail-Closed RLS Guard (ENABLE + FORCE ROW LEVEL SECURITY).
ALTER TABLE forge_kernel.project_claim_sequences ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.project_claim_sequences FORCE ROW LEVEL SECURITY;

CREATE POLICY project_claim_sequences_boundary_isolation
    ON forge_kernel.project_claim_sequences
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

REVOKE ALL ON TABLE forge_kernel.project_claim_sequences FROM PUBLIC;

DO $acl$
DECLARE
    reader_role text;
BEGIN
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = reader_role) THEN
            EXECUTE pg_catalog.format(
                'REVOKE ALL ON TABLE forge_kernel.project_claim_sequences FROM %I',
                reader_role
            );
        END IF;
    END LOOP;
END;
$acl$;

-- Runtime grants (least privilege: no DELETE or TRUNCATE on project_claim_sequences).
GRANT SELECT, INSERT, UPDATE ON forge_kernel.project_claim_sequences
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;

GRANT SELECT ON forge_kernel.project_claim_sequences
    TO forge_event_relay;
