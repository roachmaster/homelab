-- Verify M0091 Mechanical WorkState Queue & Claiming schema invariants:
--   - forge_kernel.project_claim_sequences exists, is owned by forge_agent_owner,
--     has BOTH ENABLE ROW LEVEL SECURITY and FORCE ROW LEVEL SECURITY, defines
--     the owner + visibility_boundary USING + WITH CHECK policy, and holds zero
--     PUBLIC, muse_events, or homelab_mcp privileges.
--   - All additive columns, CHECK constraints, FK, and indexes on
--     forge_kernel.work_items exist and are valid/live/ready.
--   - Least-privilege runtime grants on project_claim_sequences (zero DELETE/TRUNCATE,
--     SELECT-only for forge_event_relay).
DO $verify$
DECLARE
    col_rec      record;
    con_rec      record;
    idx_name     text;
    idx_def      text;
    runtime_role text;
    reader_role  text;
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 91 AND name = 'work_queue_claiming'
    ) THEN
        RETURN;
    END IF;

    -- 1. forge_kernel.project_claim_sequences: existence, ownership, ENABLE + FORCE RLS,
    --    owner + visibility_boundary USING/WITH CHECK policy, zero PUBLIC grants.
    IF pg_catalog.to_regclass('forge_kernel.project_claim_sequences') IS NULL THEN
        RAISE EXCEPTION 'Missing relation forge_kernel.project_claim_sequences';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_class c
         WHERE c.oid = 'forge_kernel.project_claim_sequences'::regclass
           AND c.relkind = 'r'
           AND c.relowner = 'forge_agent_owner'::regrole
           AND c.relrowsecurity
           AND c.relforcerowsecurity
    ) THEN
        RAISE EXCEPTION 'forge_kernel.project_claim_sequences missing forge_agent_owner ownership or ENABLE+FORCE ROW LEVEL SECURITY';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_policy p
         WHERE p.polrelid = 'forge_kernel.project_claim_sequences'::regclass
           AND p.polname = 'project_claim_sequences_boundary_isolation'
           AND p.polqual IS NOT NULL
           AND p.polwithcheck IS NOT NULL
           AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%forge.kernel_owner%'
           AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%forge.kernel_boundary%'
           AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%visibility_boundary%'
           AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%forge.kernel_owner%'
           AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%forge.kernel_boundary%'
           AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%visibility_boundary%'
    ) THEN
        RAISE EXCEPTION 'Missing owner+visibility_boundary USING+WITH CHECK RLS policy on forge_kernel.project_claim_sequences';
    END IF;

    IF pg_catalog.has_table_privilege(
        'public',
        'forge_kernel.project_claim_sequences',
        'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
    ) THEN
        RAISE EXCEPTION 'Unexpected PUBLIC privilege on forge_kernel.project_claim_sequences';
    END IF;

    -- 2. Expected columns on project_claim_sequences and additive columns on work_items.
    FOR col_rec IN
        SELECT *
          FROM (VALUES
              ('project_claim_sequences', 'owner_id',              'text',        true),
              ('project_claim_sequences', 'project_alias',         'text',        true),
              ('project_claim_sequences', 'visibility_boundary',   'text',        true),
              ('project_claim_sequences', 'claim_seq',             'bigint',      true),
              ('project_claim_sequences', 'updated_at',            'timestamptz', true),
              ('work_items',              'base_rank',             'integer',     true),
              ('work_items',              'enqueued_at_claim_seq', 'bigint',      true),
              ('work_items',              'required_capability',   'text',        true),
              ('work_items',              'claimed_by',            'text',        false),
              ('work_items',              'claimed_at',            'timestamptz', false),
              ('work_items',              'lease_token',           'uuid',        false),
              ('work_items',              'lease_expires_at',      'timestamptz', false),
              ('work_items',              'touched_files',         'text[]',      true),
              ('work_items',              'intake_kind',           'text',        false),
              ('work_items',              'idempotency_key',       'text',        false),
              ('work_items',              'version',               'bigint',      true)
          ) AS cols(tbl_name, col_name, col_type, not_null)
    LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_attribute a
             WHERE a.attrelid = ('forge_kernel.' || col_rec.tbl_name)::regclass
               AND a.attname = col_rec.col_name
               AND a.atttypid = col_rec.col_type::regtype
               AND a.attnotnull = col_rec.not_null
               AND NOT a.attisdropped
        ) THEN
            RAISE EXCEPTION 'Missing or mismatched M0091 column forge_kernel.%.% (expected % not_null=%)',
                col_rec.tbl_name, col_rec.col_name, col_rec.col_type, col_rec.not_null;
        END IF;
    END LOOP;

    -- 3. Validated CHECK and FOREIGN KEY constraints.
    FOR con_rec IN
        SELECT *
          FROM (VALUES
              ('project_claim_sequences', 'project_claim_sequences_claim_seq_check', 'c'),
              ('work_items',              'work_items_base_rank_check',              'c'),
              ('work_items',              'work_items_enqueued_at_claim_seq_check',  'c'),
              ('work_items',              'work_items_required_capability_check',    'c'),
              ('work_items',              'work_items_touched_files_shape_check',    'c'),
              ('work_items',              'work_items_intake_kind_check',            'c'),
              ('work_items',              'work_items_idempotency_key_check',        'c'),
              ('work_items',              'work_items_version_check',                'c'),
              ('work_items',              'work_items_claim_fields_paired_check',    'c'),
              ('work_items',              'work_items_claim_lease_interval_check',   'c'),
              ('work_items',              'work_items_queued_unclaimed_check',       'c'),
              ('work_items',              'work_items_claimed_by_fkey',              'f')
          ) AS cons(tbl_name, con_name, con_type)
    LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_constraint c
             WHERE c.conrelid = ('forge_kernel.' || con_rec.tbl_name)::regclass
               AND c.conname = con_rec.con_name
               AND c.contype::text = con_rec.con_type
               AND c.convalidated
        ) THEN
            RAISE EXCEPTION 'Missing or unvalidated M0091 constraint %.%', con_rec.tbl_name, con_rec.con_name;
        END IF;
    END LOOP;

    -- 4. Required partial claimable, GIN touched_files, idempotency unique, and lease indexes.
    FOREACH idx_name IN ARRAY ARRAY[
        'work_items_queued_claimable_idx',
        'work_items_touched_files_gin_idx',
        'work_items_owner_project_idempotency_uidx',
        'work_items_in_progress_lease_idx'
    ] LOOP
        SELECT pg_catalog.pg_get_indexdef(i.indexrelid)
          INTO idx_def
          FROM pg_catalog.pg_index i
         WHERE i.indexrelid = pg_catalog.to_regclass('forge_kernel.' || idx_name)
           AND i.indrelid = 'forge_kernel.work_items'::regclass
           AND i.indisvalid
           AND i.indisready
           AND i.indislive;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'Missing or invalid M0091 index forge_kernel.%', idx_name;
        END IF;
        IF idx_name = 'work_items_queued_claimable_idx'
           AND idx_def NOT LIKE '%WHERE (work_state = ''queued''::text)%' THEN
            RAISE EXCEPTION 'Index work_items_queued_claimable_idx must be partial on work_state = ''queued''';
        END IF;
        IF idx_name = 'work_items_touched_files_gin_idx'
           AND idx_def NOT LIKE '%USING gin%' THEN
            RAISE EXCEPTION 'Index work_items_touched_files_gin_idx must use GIN';
        END IF;
        IF idx_name = 'work_items_owner_project_idempotency_uidx'
           AND idx_def NOT LIKE 'CREATE UNIQUE INDEX%' THEN
            RAISE EXCEPTION 'Index work_items_owner_project_idempotency_uidx must be UNIQUE';
        END IF;
    END LOOP;

    -- 5. Least-privilege runtime grants on project_claim_sequences.
    FOREACH runtime_role IN ARRAY ARRAY[
        'forge_agent',
        'forge_coding_worker',
        'forge_coding_reconciler',
        'forge_pg_proxy'
    ] LOOP
        IF NOT (
            pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.project_claim_sequences', 'SELECT')
            AND pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.project_claim_sequences', 'INSERT')
            AND pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.project_claim_sequences', 'UPDATE')
        ) THEN
            RAISE EXCEPTION 'Missing SELECT/INSERT/UPDATE on project_claim_sequences for role %', runtime_role;
        END IF;
        IF pg_catalog.has_table_privilege(
            runtime_role,
            'forge_kernel.project_claim_sequences',
            'DELETE, TRUNCATE'
        ) THEN
            RAISE EXCEPTION 'Unexpected DELETE/TRUNCATE on project_claim_sequences for role %', runtime_role;
        END IF;
    END LOOP;

    IF NOT pg_catalog.has_table_privilege('forge_event_relay', 'forge_kernel.project_claim_sequences', 'SELECT')
       OR pg_catalog.has_table_privilege(
           'forge_event_relay',
           'forge_kernel.project_claim_sequences',
           'INSERT, UPDATE, DELETE, TRUNCATE'
       ) THEN
        RAISE EXCEPTION 'Unexpected forge_event_relay privileges on forge_kernel.project_claim_sequences';
    END IF;

    -- 6. M59 guard: optional reader roles (muse_events, homelab_mcp) hold ZERO M0091 grants.
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF pg_catalog.to_regrole(reader_role) IS NOT NULL THEN
            IF pg_catalog.has_table_privilege(
                reader_role,
                'forge_kernel.project_claim_sequences',
                'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
            ) THEN
                RAISE EXCEPTION 'Unexpected % privilege on forge_kernel.project_claim_sequences', reader_role;
            END IF;
        END IF;
    END LOOP;
END;
$verify$;
