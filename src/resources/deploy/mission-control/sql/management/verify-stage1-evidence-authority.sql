-- Verify M0092 Authenticated Stage-1 Evidence Authority schema invariants:
--   - principal_session_bindings, stage1_evidence_tx_proofs, and
--     stage1_evidence_attestations exist, are owned by forge_agent_owner,
--     have BOTH ENABLE and FORCE ROW LEVEL SECURITY with owner +
--     visibility_boundary USING + WITH CHECK policies, and hold zero PUBLIC,
--     muse_events, or homelab_mcp privileges.
--   - Zero runtime write privileges on all three tables; zero privileges at all
--     on private stage1_evidence_tx_proofs for runtime roles.
--   - Zero EXECUTE privileges on forge_kernel.append_stage1_evidence(...) for
--     PUBLIC, optional readers, and all 8 shared runtime roles.
--   - Append-only mutation trigger on stage1_evidence_attestations,
--     BEFORE INSERT guard trigger and RESTRICTIVE INSERT policy on sub_events,
--     validated constraints, indexes, and guardian resolver grants.
DO $verify$
DECLARE
    tbl          text;
    fn_sig       text;
    con_rec      record;
    idx_name     text;
    runtime_role text;
    reader_role  text;
    append_sig   constant text :=
        'forge_kernel.append_stage1_evidence(uuid,bigint,bigint,uuid,text,text,text,uuid[],text,text,text,text,text,text,text,text,text,bytea,timestamp with time zone)';
    resolve_sig  constant text :=
        'forge_kernel.resolve_stage1_evidence(text,text,uuid,text,text,text,text)';
    resolve_orch_sig constant text :=
        'forge_kernel.resolve_stage1_evidence_for_orchestration(text,text,uuid,text,text,text)';
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 92 AND name = 'stage1_evidence_authority'
    ) THEN
        RETURN;
    END IF;

    -- 1. All 3 new tables: existence, forge_agent_owner ownership, ENABLE+FORCE RLS,
    --    owner + visibility_boundary USING+WITH CHECK policy, zero PUBLIC privileges.
    FOREACH tbl IN ARRAY ARRAY[
        'principal_session_bindings',
        'stage1_evidence_tx_proofs',
        'stage1_evidence_attestations'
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
               AND c.relforcerowsecurity
        ) THEN
            RAISE EXCEPTION 'forge_kernel.% missing forge_agent_owner ownership or ENABLE+FORCE ROW LEVEL SECURITY', tbl;
        END IF;

        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_policy p
             WHERE p.polrelid = ('forge_kernel.' || tbl)::regclass
               AND p.polname = tbl || '_boundary_isolation'
               AND p.polqual IS NOT NULL
               AND p.polwithcheck IS NOT NULL
               AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%forge.kernel_owner%'
               AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%forge.kernel_boundary%'
               AND pg_catalog.pg_get_expr(p.polqual, p.polrelid) LIKE '%visibility_boundary%'
               AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%forge.kernel_owner%'
               AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%forge.kernel_boundary%'
               AND pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid) LIKE '%visibility_boundary%'
        ) THEN
            RAISE EXCEPTION 'Missing owner+visibility_boundary USING+WITH CHECK RLS policy on forge_kernel.%', tbl;
        END IF;

        IF pg_catalog.has_table_privilege(
            'public',
            'forge_kernel.' || tbl,
            'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) THEN
            RAISE EXCEPTION 'Unexpected PUBLIC privilege on forge_kernel.%', tbl;
        END IF;
    END LOOP;

    -- 2. All 7 M0092 functions exist, are owned by forge_agent_owner, and deny PUBLIC EXECUTE.
    FOREACH fn_sig IN ARRAY ARRAY[
        'forge_kernel._reject_stage1_evidence_attestations_mutation()',
        'forge_kernel._sub_event_stage1_authorized(uuid,text)',
        'forge_kernel._sub_event_actor_session_allowed(text)',
        'forge_kernel._enforce_sub_event_stage1_authority()',
        append_sig,
        resolve_sig,
        resolve_orch_sig
    ] LOOP
        IF pg_catalog.to_regprocedure(fn_sig) IS NULL THEN
            RAISE EXCEPTION 'Missing M0092 function %', fn_sig;
        END IF;
        IF EXISTS (
            SELECT FROM pg_catalog.pg_proc p
             WHERE p.oid = pg_catalog.to_regprocedure(fn_sig)
               AND p.proowner <> 'forge_agent_owner'::regrole
        ) THEN
            RAISE EXCEPTION 'Unexpected owner on M0092 function %', fn_sig;
        END IF;
        IF pg_catalog.has_function_privilege('public', fn_sig, 'EXECUTE') THEN
            RAISE EXCEPTION 'Unexpected PUBLIC EXECUTE privilege on %', fn_sig;
        END IF;
    END LOOP;

    -- 3. Validated constraints and indexes.
    FOR con_rec IN
        SELECT *
          FROM (VALUES
              ('principal_session_bindings',   'principal_session_bindings_db_role_check',       'c'),
              ('principal_session_bindings',   'principal_session_bindings_principal_fkey',      'f'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_sub_event_id_fkey', 'f'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_seq_check',         'c'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_locator_check',     'c'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_artifact_fkey',     'f'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_policy_fkey',       'f'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_rule_check',        'c'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_tree_sha_check',    'c'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_db_role_fkey',      'f'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_principal_fkey',    'f'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_sub_event_fkey',    'f'),
              ('stage1_evidence_attestations', 'stage1_evidence_attestations_locator_sha_uidx',  'u')
          ) AS cons(tbl_name, con_name, con_type)
    LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_constraint c
             WHERE c.conrelid = ('forge_kernel.' || con_rec.tbl_name)::regclass
               AND c.conname = con_rec.con_name
               AND c.contype::text = con_rec.con_type
               AND c.convalidated
        ) THEN
            RAISE EXCEPTION 'Missing or unvalidated M0092 constraint %.%', con_rec.tbl_name, con_rec.con_name;
        END IF;
    END LOOP;

    FOREACH idx_name IN ARRAY ARRAY[
        'principal_session_bindings_owner_principal_idx',
        'stage1_evidence_attestations_resolve_idx',
        'stage1_evidence_attestations_corr_idx'
    ] LOOP
        IF NOT EXISTS (
            SELECT FROM pg_catalog.pg_index i
             WHERE i.indexrelid = pg_catalog.to_regclass('forge_kernel.' || idx_name)
               AND i.indisvalid
               AND i.indisready
               AND i.indislive
        ) THEN
            RAISE EXCEPTION 'Missing or invalid M0092 index forge_kernel.%', idx_name;
        END IF;
    END LOOP;

    -- 4. Append-only trigger on stage1_evidence_attestations, BEFORE INSERT trigger &
    --    RESTRICTIVE INSERT policy on forge_kernel.sub_events.
    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_trigger t
         WHERE t.tgrelid = 'forge_kernel.stage1_evidence_attestations'::regclass
           AND t.tgname = 'stage1_evidence_attestations_append_only_guard'
           AND NOT t.tgisinternal
    ) THEN
        RAISE EXCEPTION 'Missing append-only trigger stage1_evidence_attestations_append_only_guard';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_trigger t
         WHERE t.tgrelid = 'forge_kernel.sub_events'::regclass
           AND t.tgname = 'sub_events_stage1_evidence_authority_guard'
           AND NOT t.tgisinternal
    ) THEN
        RAISE EXCEPTION 'Missing BEFORE INSERT trigger sub_events_stage1_evidence_authority_guard on forge_kernel.sub_events';
    END IF;

    IF NOT EXISTS (
        SELECT FROM pg_catalog.pg_policies
         WHERE schemaname = 'forge_kernel'
           AND tablename = 'sub_events'
           AND policyname = 'sub_events_stage1_evidence_authority'
           AND permissive = 'RESTRICTIVE'
           AND cmd = 'INSERT'
           AND with_check LIKE '%_sub_event_actor_session_allowed%'
           AND with_check LIKE '%_sub_event_stage1_authorized%'
    ) THEN
        RAISE EXCEPTION 'Missing or incomplete restrictive INSERT policy sub_events_stage1_evidence_authority on forge_kernel.sub_events';
    END IF;

    -- 5. Least-privilege runtime ACLs:
    --    - No runtime role may write to principal_session_bindings or stage1_evidence_attestations.
    --    - No runtime role has any privilege on stage1_evidence_tx_proofs.
    --    - No shared runtime role has EXECUTE on append_stage1_evidence(...).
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
        IF pg_catalog.has_table_privilege(
            runtime_role,
            'forge_kernel.principal_session_bindings',
            'INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) OR pg_catalog.has_table_privilege(
            runtime_role,
            'forge_kernel.stage1_evidence_attestations',
            'INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) OR pg_catalog.has_table_privilege(
            runtime_role,
            'forge_kernel.stage1_evidence_tx_proofs',
            'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
        ) OR pg_catalog.has_function_privilege(runtime_role, append_sig, 'EXECUTE') THEN
            RAISE EXCEPTION 'Unexpected M0092 write or append_stage1_evidence privilege for shared role %', runtime_role;
        END IF;
    END LOOP;

    -- Guardian / reconciler / runner / proxy read & resolve privileges.
    FOREACH runtime_role IN ARRAY ARRAY[
        'forge_agent',
        'forge_coding_reconciler',
        'forge_pg_proxy'
    ] LOOP
        IF NOT pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.principal_session_bindings', 'SELECT')
           OR NOT pg_catalog.has_table_privilege(runtime_role, 'forge_kernel.stage1_evidence_attestations', 'SELECT')
           OR NOT pg_catalog.has_function_privilege(runtime_role, resolve_sig, 'EXECUTE')
           OR NOT pg_catalog.has_function_privilege(runtime_role, resolve_orch_sig, 'EXECUTE') THEN
            RAISE EXCEPTION 'Missing M0092 SELECT or resolver EXECUTE privilege for role %', runtime_role;
        END IF;
    END LOOP;

    -- sub_events writer roles need EXECUTE on the RLS predicates only.
    FOREACH runtime_role IN ARRAY ARRAY[
        'forge_agent',
        'forge_coding_worker',
        'forge_coding_reconciler',
        'forge_gpu_worker',
        'forge_pg_proxy',
        'forge_workspace_supervisor'
    ] LOOP
        IF NOT pg_catalog.has_function_privilege(
                runtime_role,
                'forge_kernel._sub_event_stage1_authorized(uuid,text)',
                'EXECUTE'
            )
           OR NOT pg_catalog.has_function_privilege(
                runtime_role,
                'forge_kernel._sub_event_actor_session_allowed(text)',
                'EXECUTE'
            ) THEN
            RAISE EXCEPTION 'Missing sub_events Stage-1 RLS predicate EXECUTE grant for role %', runtime_role;
        END IF;
    END LOOP;

    -- Optional external reader roles hold zero privileges on M0092 tables and functions.
    FOREACH reader_role IN ARRAY ARRAY['muse_events', 'homelab_mcp'] LOOP
        IF pg_catalog.to_regrole(reader_role) IS NOT NULL THEN
            FOREACH tbl IN ARRAY ARRAY[
                'principal_session_bindings',
                'stage1_evidence_tx_proofs',
                'stage1_evidence_attestations'
            ] LOOP
                IF pg_catalog.has_table_privilege(
                    reader_role,
                    'forge_kernel.' || tbl,
                    'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'
                ) THEN
                    RAISE EXCEPTION 'Unexpected privilege for % on forge_kernel.%', reader_role, tbl;
                END IF;
            END LOOP;
            FOREACH fn_sig IN ARRAY ARRAY[append_sig, resolve_sig, resolve_orch_sig] LOOP
                IF pg_catalog.has_function_privilege(reader_role, fn_sig, 'EXECUTE') THEN
                    RAISE EXCEPTION 'Unexpected EXECUTE privilege for % on %', reader_role, fn_sig;
                END IF;
            END LOOP;
        END IF;
    END LOOP;
END;
$verify$;
