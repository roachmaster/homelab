-- Verify M0090 Wave-5 SDLC Contracts & FEBOK Kernel schema invariants:
--   - All 8 base tables exist, are owned by forge_agent_owner, enable RLS with
--     USING + WITH CHECK policies, and have zero PUBLIC privileges.
--   - All 6 views exist, are owned by forge_agent_owner, set security_invoker=true,
--     and have zero PUBLIC privileges.
--   - All 3 trigger functions are owned by forge_agent_owner, pin search_path,
--     and have zero PUBLIC EXECUTE privileges.
--   - stage_facts is strictly append-only (zero UPDATE/DELETE/TRUNCATE grants and
--     statement-level guard trigger).
--   - defect_taxonomy holds the exact 23 spec SS5.1 codes and is SELECT-only for
--     runtime roles.
--   - Locked CHECK constraints and active-WIP partial index are validated.
--   - Optional reader roles (muse_events, homelab_mcp) have zero privileges.
DO $verify$
DECLARE
    tbl            text;
    vw             text;
    fn_sig         text;
    runtime_role   text;
    reader_role    text;
    con_rec        record;
    taxonomy_count bigint;
    expected_codes text[] := ARRAY[
        'REQ-01', 'REQ-02', 'REQ-03', 'REQ-04', 'REQ-05',
        'CMP-01', 'CMP-02', 'CMP-03',
        'PLN-01', 'PLN-02',
        'IMP-01', 'IMP-02', 'IMP-03',
        'TST-01', 'TST-02', 'TST-03', 'TST-04',
        'INT-01',
        'CFG-01',
        'ENV-01',
        'GOV-01', 'GOV-02', 'GOV-03'
    ];
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 90 AND name = 'sdlc_febok_kernel'
    ) THEN
        RETURN;
    END IF;

    -- 1. Base tables: ownership, RLS enabled + USING/WITH CHECK policy, zero PUBLIC privileges.
    FOREACH tbl IN ARRAY ARRAY[
        'work_items',
        'stage_facts',
        'transition_block_decisions',
        'work_dependencies',
        'defect_taxonomy',
        'defect_rcas',
        'requirement_contracts',
        'comprehension_manifests'
    ] LOOP
        IF pg_catalog.to_regclass('forge_kernel.' || tbl) IS NULL THEN
            RAISE EXCEPTION 'Missing relation forge_kernel.%', tbl;
        END IF;
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_class c
             WHERE c.oid = ('forge_kernel.' || tbl)::regclass
               AND c.relkind = 'r'
               AND c.relowner = 'forge_agent_owner'::regrole
               AND c.relrowsecurity
        ) THEN
            RAISE EXCEPTION 'Unexpected owner or disabled RLS on forge_kernel.%', tbl;
        END IF;
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_policy p
             WHERE p.polrelid = ('forge_kernel.' || tbl)::regclass
               AND p.polqual IS NOT NULL
               AND p.polwithcheck IS NOT NULL
        ) THEN
            RAISE EXCEPTION 'Missing USING+WITH CHECK RLS policy on forge_kernel.%', tbl;
        END IF;
        IF pg_catalog.has_table_privilege(
            'public',
            'forge_kernel.' || tbl,
            'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) THEN
            RAISE EXCEPTION 'Unexpected PUBLIC privilege on forge_kernel.%', tbl;
        END IF;
    END LOOP;

    -- 2. Views: ownership, PG16 security_invoker=true, zero PUBLIC privileges.
    FOREACH vw IN ARRAY ARRAY[
        'work_dependency_satisfaction_v',
        'dora_metrics_v',
        'toc_wip_aging_v',
        'toc_authorization_gate_dwell_v',
        'toc_authorization_gate_summary_v',
        'defect_escape_distribution_v'
    ] LOOP
        IF pg_catalog.to_regclass('forge_kernel.' || vw) IS NULL THEN
            RAISE EXCEPTION 'Missing view forge_kernel.%', vw;
        END IF;
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_class c
             WHERE c.oid = ('forge_kernel.' || vw)::regclass
               AND c.relkind = 'v'
               AND c.relowner = 'forge_agent_owner'::regrole
               AND EXISTS (
                   SELECT 1
                     FROM pg_catalog.unnest(COALESCE(c.reloptions, ARRAY[]::text[])) opt
                    WHERE pg_catalog.lower(opt) IN (
                        'security_invoker=true',
                        'security_invoker=on',
                        'security_invoker=1'
                    )
               )
        ) THEN
            RAISE EXCEPTION 'View forge_kernel.% missing forge_agent_owner ownership or security_invoker=true', vw;
        END IF;
        IF pg_catalog.has_table_privilege(
            'public',
            'forge_kernel.' || vw,
            'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) THEN
            RAISE EXCEPTION 'Unexpected PUBLIC privilege on view forge_kernel.%', vw;
        END IF;
    END LOOP;

    -- 3. Trigger functions: ownership, pinned search_path, zero PUBLIC EXECUTE.
    FOREACH fn_sig IN ARRAY ARRAY[
        'forge_kernel._reject_stage_facts_mutation()',
        'forge_kernel._reject_work_dependency_cycle()',
        'forge_kernel._validate_defect_rca_codes()'
    ] LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_proc p
             WHERE p.oid = fn_sig::regprocedure
               AND p.proowner = 'forge_agent_owner'::regrole
               AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
               AND NOT pg_catalog.has_function_privilege('public', p.oid, 'EXECUTE')
        ) THEN
            RAISE EXCEPTION 'Missing or unsafe M0090 trigger function: %', fn_sig;
        END IF;
    END LOOP;

    -- 4. Locked CHECK constraints (validated) & active-WIP partial index.
    FOR con_rec IN
        SELECT *
          FROM (VALUES
              ('work_items',                 'work_items_work_state_check'),
              ('work_items',                 'work_items_terminal_outcome_check'),
              ('work_items',                 'work_items_terminal_closure_check'),
              ('work_items',                 'work_items_terminal_fields_paired_check'),
              ('stage_facts',                'stage_facts_kind_check'),
              ('transition_block_decisions', 'transition_block_decisions_block_kind_check'),
              ('transition_block_decisions', 'transition_block_decisions_interval_check'),
              ('work_dependencies',          'work_dependencies_required_stage_fact_check'),
              ('work_dependencies',          'work_dependencies_no_self_edge_check'),
              ('defect_rcas',                'defect_rcas_codes_nonempty_check')
          ) AS c(tbl_name, con_name)
    LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_constraint c
             WHERE c.conrelid = ('forge_kernel.' || con_rec.tbl_name)::regclass
               AND c.conname = con_rec.con_name
               AND c.contype = 'c'
               AND c.convalidated
        ) THEN
            RAISE EXCEPTION 'Missing or unvalidated CHECK constraint %.%', con_rec.tbl_name, con_rec.con_name;
        END IF;
    END LOOP;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_index i
         WHERE i.indexrelid = pg_catalog.to_regclass('forge_kernel.work_items_active_wip_idx')
           AND i.indrelid = 'forge_kernel.work_items'::regclass
           AND i.indisvalid
           AND i.indisready
           AND i.indislive
    ) THEN
        RAISE EXCEPTION 'Missing or invalid partial index forge_kernel.work_items_active_wip_idx';
    END IF;

    -- 5. Append-only stage_facts guard & triggers.
    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_trigger t
         WHERE t.tgrelid = 'forge_kernel.stage_facts'::regclass
           AND t.tgname = 'stage_facts_append_only_guard'
           AND NOT t.tgisinternal
    ) OR NOT EXISTS (
        SELECT FROM pg_catalog.pg_trigger t
         WHERE t.tgrelid = 'forge_kernel.work_dependencies'::regclass
           AND t.tgname = 'work_dependencies_dag_acyclic_guard'
           AND NOT t.tgisinternal
    ) OR NOT EXISTS (
        SELECT FROM pg_catalog.pg_trigger t
         WHERE t.tgrelid = 'forge_kernel.defect_rcas'::regclass
           AND t.tgname = 'defect_rcas_validate_codes'
           AND NOT t.tgisinternal
    ) THEN
        RAISE EXCEPTION 'Missing required M0090 enforcement trigger';
    END IF;

    FOREACH runtime_role IN ARRAY ARRAY[
        'forge_agent',
        'forge_coding_worker',
        'forge_coding_reconciler',
        'forge_gpu_worker',
        'forge_event_relay',
        'forge_pg_proxy',
        'muse_proxy_writer',
        'forge_workspace_supervisor'
    ] LOOP
        IF pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.stage_facts', 'UPDATE, DELETE, TRUNCATE') THEN
            RAISE EXCEPTION 'Append-only stage_facts privilege violated for role %', runtime_role;
        END IF;
        IF pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.defect_taxonomy', 'INSERT, UPDATE, DELETE, TRUNCATE') THEN
            RAISE EXCEPTION 'Read-only defect_taxonomy privilege violated for role %', runtime_role;
        END IF;
    END LOOP;

    -- 6. Defect taxonomy seeded with the exact 23 spec SS5.1 codes.
    SELECT count(*) INTO taxonomy_count FROM forge_kernel.defect_taxonomy;
    IF taxonomy_count <> 23
       OR EXISTS (
           SELECT 1
             FROM pg_catalog.unnest(expected_codes) AS e(code)
            WHERE NOT EXISTS (
                SELECT 1 FROM forge_kernel.defect_taxonomy t WHERE t.code = e.code
            )
       )
       OR EXISTS (
           SELECT 1
             FROM forge_kernel.defect_taxonomy t
            WHERE NOT (t.code = ANY(expected_codes))
       ) THEN
        RAISE EXCEPTION 'forge_kernel.defect_taxonomy drift: expected exact 23 spec SS5.1 codes, got %', taxonomy_count;
    END IF;

    -- 7. Optional reader roles (muse_events, homelab_mcp) hold zero M0090 privileges.
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF pg_catalog.to_regrole(reader_role) IS NOT NULL THEN
            FOREACH tbl IN ARRAY ARRAY[
                'work_items',
                'stage_facts',
                'transition_block_decisions',
                'work_dependencies',
                'defect_taxonomy',
                'defect_rcas',
                'requirement_contracts',
                'comprehension_manifests',
                'work_dependency_satisfaction_v',
                'dora_metrics_v',
                'toc_wip_aging_v',
                'toc_authorization_gate_dwell_v',
                'toc_authorization_gate_summary_v',
                'defect_escape_distribution_v'
            ] LOOP
                IF pg_catalog.has_table_privilege(
                    reader_role,
                    'forge_kernel.' || tbl,
                    'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
                ) THEN
                    RAISE EXCEPTION 'Unexpected % privilege on forge_kernel.%', reader_role, tbl;
                END IF;
            END LOOP;
            FOREACH fn_sig IN ARRAY ARRAY[
                'forge_kernel._reject_stage_facts_mutation()',
                'forge_kernel._reject_work_dependency_cycle()',
                'forge_kernel._validate_defect_rca_codes()'
            ] LOOP
                IF pg_catalog.has_function_privilege(reader_role, fn_sig::regprocedure, 'EXECUTE') THEN
                    RAISE EXCEPTION 'Unexpected % EXECUTE privilege on %', reader_role, fn_sig;
                END IF;
            END LOOP;
        END IF;
    END LOOP;
END;
$verify$;
