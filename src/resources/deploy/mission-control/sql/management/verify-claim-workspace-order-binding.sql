-- Verify the claim binding identity, reservation lifecycle, and scoped access.
--   - forge_kernel.work_claim_workspace_bindings exists, is owned by forge_agent_owner,
--     has BOTH ENABLE ROW LEVEL SECURITY and FORCE ROW LEVEL SECURITY, defines the
--     owner + visibility_boundary USING + WITH CHECK policy, and holds zero PUBLIC,
--     muse_events, or homelab_mcp privileges.
--   - All columns, validated CHECK/FK/UNIQUE constraints, lookup indexes, and the
--     immutability trigger + function exist and are valid/live/ready.
--   - Runtime mutation is limited to superseding reservations at schema head 97.
DO $verify$
DECLARE
    has_reservations boolean := EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 97 AND name = 'workspace_claim_reservation'
    );
    col_rec      record;
    con_rec      record;
    idx_name     text;
    runtime_role text;
    reader_role  text;
    fn_sig       constant text := 'forge_kernel._reject_work_claim_workspace_bindings_mutation()';
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 94 AND name = 'claim_workspace_order_binding'
    ) THEN
        RETURN;
    END IF;

    -- 1. Table existence, ownership, ENABLE + FORCE RLS, owner + visibility_boundary
    --    USING/WITH CHECK policy, zero PUBLIC privileges.
    IF pg_catalog.to_regclass('forge_kernel.work_claim_workspace_bindings') IS NULL THEN
        RAISE EXCEPTION 'Missing relation forge_kernel.work_claim_workspace_bindings';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_class c
         WHERE c.oid = 'forge_kernel.work_claim_workspace_bindings'::regclass
           AND c.relkind = 'r'
           AND c.relowner = 'forge_agent_owner'::regrole
           AND c.relrowsecurity
           AND c.relforcerowsecurity
    ) THEN
        RAISE EXCEPTION 'forge_kernel.work_claim_workspace_bindings missing forge_agent_owner ownership or ENABLE+FORCE ROW LEVEL SECURITY';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_policy p
         WHERE p.polrelid = 'forge_kernel.work_claim_workspace_bindings'::regclass
           AND p.polname = 'work_claim_workspace_bindings_boundary_isolation'
           AND p.polqual IS NOT NULL
           AND p.polwithcheck IS NOT NULL
           AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%forge.kernel_owner%'
           AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%forge.kernel_boundary%'
           AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%visibility_boundary%'
           AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%forge.kernel_owner%'
           AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%forge.kernel_boundary%'
           AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%visibility_boundary%'
    ) THEN
        RAISE EXCEPTION 'Missing owner+visibility_boundary USING+WITH CHECK RLS policy on forge_kernel.work_claim_workspace_bindings';
    END IF;

    IF pg_catalog.has_table_privilege(
        'public',
        'forge_kernel.work_claim_workspace_bindings',
        'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
    ) THEN
        RAISE EXCEPTION 'Unexpected PUBLIC privilege on forge_kernel.work_claim_workspace_bindings';
    END IF;

    -- 2. Expected columns on work_claim_workspace_bindings.
    FOR col_rec IN
        SELECT *
          FROM (VALUES
              ('claim_id',              'uuid',        true),
              ('owner_id',              'text',        true),
              ('project_alias',         'text',        true),
              ('visibility_boundary',   'text',        true),
              ('work_item_id',          'uuid',        true),
              ('claimed_by',            'text',        true),
              ('workspace_order_lease', 'uuid',        true),
              ('writer_job_uid',        'uuid',        NOT has_reservations),
              ('claimed_at',            'timestamptz', true)
          ) AS cols(col_name, col_type, not_null)
    LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_attribute a
             WHERE a.attrelid = 'forge_kernel.work_claim_workspace_bindings'::regclass
               AND a.attname = col_rec.col_name
               AND a.atttypid = col_rec.col_type::regtype
               AND a.attnotnull = col_rec.not_null
               AND NOT a.attisdropped
        ) THEN
            RAISE EXCEPTION 'Missing or mismatched M0094 column forge_kernel.work_claim_workspace_bindings.% (expected % not_null=%)',
                col_rec.col_name, col_rec.col_type, col_rec.not_null;
        END IF;
    END LOOP;

    -- 3. Validated PRIMARY KEY, CHECK, UNIQUE, and FOREIGN KEY constraints.
    FOR con_rec IN
        SELECT *
          FROM (VALUES
              ('work_claim_workspace_bindings_pkey',                      'p'),
              ('work_claim_workspace_bindings_claim_id_check',            'c'),
              ('work_claim_workspace_bindings_owner_id_check',            'c'),
              ('work_claim_workspace_bindings_project_alias_check',       'c'),
              ('work_claim_workspace_bindings_visibility_boundary_check', 'c'),
              ('work_claim_workspace_bindings_order_lease_check',         'c'),
              ('work_claim_workspace_bindings_writer_job_uid_check',      'c'),
              ('work_claim_workspace_bindings_claimed_by_fkey',           'f'),
              ('work_claim_workspace_bindings_work_item_fkey',            'f'),
              ('work_claim_workspace_bindings_order_lease_uidx',          'u'),
              ('work_claim_workspace_bindings_writer_job_uid_uidx',       'u')
          ) AS cons(con_name, con_type)
         WHERE NOT has_reservations OR con_name <> 'work_claim_workspace_bindings_order_lease_uidx'
    LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_constraint c
             WHERE c.conrelid = 'forge_kernel.work_claim_workspace_bindings'::regclass
               AND c.conname = con_rec.con_name
               AND c.contype::text = con_rec.con_type
               AND c.convalidated
        ) THEN
            RAISE EXCEPTION 'Missing or unvalidated M0094 constraint work_claim_workspace_bindings.%', con_rec.con_name;
        END IF;
    END LOOP;

    -- 4. Lookup indexes valid/ready/live.
    FOREACH idx_name IN ARRAY ARRAY[
        'work_claim_workspace_bindings_work_item_idx',
        'work_claim_workspace_bindings_order_join_idx'
    ] LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_index i
             WHERE i.indexrelid = pg_catalog.to_regclass('forge_kernel.' || idx_name)
               AND i.indrelid = 'forge_kernel.work_claim_workspace_bindings'::regclass
               AND i.indisvalid
               AND i.indisready
               AND i.indislive
        ) THEN
            RAISE EXCEPTION 'Missing or invalid M0094 index forge_kernel.%', idx_name;
        END IF;
    END LOOP;

    IF has_reservations THEN
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_index i
             WHERE i.indexrelid = pg_catalog.to_regclass('forge_kernel.work_claim_workspace_bindings_active_order_uidx')
               AND i.indrelid = 'forge_kernel.work_claim_workspace_bindings'::regclass
               AND i.indisunique AND i.indisvalid AND i.indisready AND i.indislive
               AND pg_catalog.pg_get_indexdef(i.indexrelid, 1, false) = 'workspace_order_lease'
               AND pg_catalog.pg_get_expr(i.indpred, i.indrelid) = '(superseded_at IS NULL)'
        ) THEN
            RAISE EXCEPTION 'Missing active workspace lease uniqueness';
        END IF;
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_trigger t
             WHERE t.tgrelid = 'forge_kernel.work_claim_workspace_bindings'::regclass
               AND t.tgname = 'work_claim_workspace_bindings_update_guard'
               AND t.tgenabled = 'O'
               AND t.tgfoid = pg_catalog.to_regprocedure('forge_kernel._guard_workspace_claim_update()')
        ) THEN
            RAISE EXCEPTION 'Missing workspace claim update guard';
        END IF;
    END IF;

    -- 5. Immutability trigger and function ownership/search_path/ACL.
    IF pg_catalog.to_regprocedure(fn_sig) IS NULL THEN
        RAISE EXCEPTION 'Missing M0094 function %', fn_sig;
    END IF;
    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_proc p
         WHERE p.oid = pg_catalog.to_regprocedure(fn_sig)
           AND p.proowner = 'forge_agent_owner'::regrole
           AND 'search_path=pg_catalog, pg_temp' = ANY(p.proconfig)
    ) THEN
        RAISE EXCEPTION 'Unexpected owner or search_path on M0094 function %', fn_sig;
    END IF;
    IF pg_catalog.has_function_privilege('public', fn_sig, 'EXECUTE') THEN
        RAISE EXCEPTION 'Unexpected PUBLIC EXECUTE privilege on %', fn_sig;
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_trigger t
         WHERE t.tgrelid = 'forge_kernel.work_claim_workspace_bindings'::regclass
           AND t.tgname = 'work_claim_workspace_bindings_immutable_guard'
           AND NOT t.tgisinternal
           AND t.tgenabled = 'O'
           AND t.tgfoid = pg_catalog.to_regprocedure(fn_sig)
    ) THEN
        RAISE EXCEPTION 'Missing or disabled immutability trigger on forge_kernel.work_claim_workspace_bindings';
    END IF;

    -- 6. Scoped runtime grants.
    FOREACH runtime_role IN ARRAY ARRAY[
        'forge_agent',
        'forge_coding_worker',
        'forge_coding_reconciler',
        'forge_pg_proxy'
    ] LOOP
        IF NOT (
            pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.work_claim_workspace_bindings', 'SELECT')
            AND pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.work_claim_workspace_bindings', 'INSERT')
        ) THEN
            RAISE EXCEPTION 'Missing SELECT/INSERT on work_claim_workspace_bindings for role %', runtime_role;
        END IF;
        IF pg_catalog.has_table_privilege(
            runtime_role,
            'forge_kernel.work_claim_workspace_bindings',
            'UPDATE, DELETE, TRUNCATE'
        ) THEN
            RAISE EXCEPTION 'Unexpected UPDATE/DELETE/TRUNCATE on work_claim_workspace_bindings for role %', runtime_role;
        END IF;
        IF has_reservations AND (
            NOT pg_catalog.has_column_privilege(runtime_role, 'forge_kernel.work_claim_workspace_bindings', 'superseded_at', 'UPDATE')
            OR pg_catalog.has_column_privilege(runtime_role, 'forge_kernel.work_claim_workspace_bindings', 'writer_job_uid', 'UPDATE')
        ) THEN
            RAISE EXCEPTION 'Unexpected workspace claim lifecycle grants for role %', runtime_role;
        END IF;
    END LOOP;

    IF NOT pg_catalog.has_table_privilege('forge_event_relay', 'forge_kernel.work_claim_workspace_bindings', 'SELECT')
       OR pg_catalog.has_table_privilege(
           'forge_event_relay',
           'forge_kernel.work_claim_workspace_bindings',
           'INSERT, UPDATE, DELETE, TRUNCATE'
       ) THEN
        RAISE EXCEPTION 'Unexpected forge_event_relay privileges on forge_kernel.work_claim_workspace_bindings';
    END IF;

    -- 7. M59 guard: optional reader roles (muse_events, homelab_mcp) hold ZERO M0094 grants.
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF pg_catalog.to_regrole(reader_role) IS NOT NULL THEN
            IF pg_catalog.has_table_privilege(
                reader_role,
                'forge_kernel.work_claim_workspace_bindings',
                'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
            ) OR pg_catalog.has_function_privilege(reader_role, fn_sig, 'EXECUTE') THEN
                RAISE EXCEPTION 'Unexpected % privilege on M0094 claim binding objects', reader_role;
            END IF;
        END IF;
    END LOOP;
END;
$verify$;
