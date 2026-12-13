-- Pin the M96 DDL and the replacement evidence authority bodies.
DO $verify_m96$
DECLARE
    expected record;
    actual text;
    binding constant text := 'forge_kernel.orchestration_stage_policy_bindings';
BEGIN
    IF NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version = 96) THEN
        RETURN;
    END IF;
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 96 AND name = 'stage_scoped_policy_binding'
    ) THEN
        RAISE EXCEPTION 'M96 migration identity drift';
    END IF;
    FOR expected IN SELECT * FROM (VALUES
        ('forge_kernel._reject_stage_policy_binding_mutation()','b64982ab7a3888db0dd8cb601418b765cd2bc56fdad291c47ff78132b566fe25', 'plpgsql', false, 'v'),
        ('forge_kernel._protect_frozen_stage_policy()','81ddc6860d5ab439f5173bdf245ebe4c91551da03983eda9547cd3c03deef63e', 'plpgsql', false, 'v'),
        ('forge_kernel._bind_admitted_stage_policies()','6a652be55fda39748c50c196c66997a59b06045c3075ee4ec6b805b7b87976dc', 'plpgsql', true, 'v'),
        ('forge_kernel.append_stage1_evidence(uuid,bigint,bigint,uuid,text,text,text,uuid[],text,text,text,text,text,text,text,text,text,bytea,timestamptz)','331323bc35d8976d4114e6739176d75d75a1bdfc84226f5302e6178b278e305f', 'plpgsql', true, 'v'),
        ('forge_kernel.resolve_stage1_evidence(text,text,uuid,text,text,text,text)','dd630d750ab1ebe82c11e1a5df335a25309309cc11e8b0779f1fae5cfbde12a9', 'sql', false, 's'),
        ('forge_kernel.resolve_stage1_evidence_for_orchestration(text,text,uuid,text,text,text)','7b1c8b04d8d6defdcecf2a13a89616c663fba0051c8788b61318b960400b1a6d', 'sql', false, 's')
    ) AS expected(signature, body_sha256, language, security_definer, volatility) LOOP
        SELECT encode(sha256(convert_to(p.prosrc, 'UTF8')), 'hex') INTO actual
          FROM pg_proc p JOIN pg_language l ON l.oid = p.prolang
         WHERE p.oid = to_regprocedure(expected.signature)
           AND p.proowner = 'forge_agent_owner'::regrole
           AND p.prokind = 'f'
           AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
           AND p.prosecdef = expected.security_definer
           AND p.provolatile = expected.volatility::"char"
           AND l.lanname = expected.language;
        IF actual IS DISTINCT FROM expected.body_sha256
           OR has_function_privilege('public', expected.signature, 'EXECUTE') THEN
            RAISE EXCEPTION 'M96 function drift: %', expected.signature;
        END IF;
    END LOOP;

    IF NOT EXISTS (
        SELECT FROM pg_class
         WHERE oid = to_regclass(binding)
           AND relowner = 'forge_agent_owner'::regrole AND relkind = 'r'
           AND relrowsecurity AND relforcerowsecurity
    ) OR ARRAY(
        SELECT attname::text || ':' || format_type(atttypid, atttypmod)
          FROM pg_attribute WHERE attrelid = to_regclass(binding)
           AND attnum > 0 AND NOT attisdropped AND attnotnull ORDER BY attnum
    ) IS DISTINCT FROM ARRAY['correlation_id:uuid', 'policy_scope:text', 'policy_digest:text', 'root_policy_digest:text']
    OR NOT EXISTS (
        SELECT FROM pg_constraint
         WHERE conrelid = to_regclass(binding)
           AND pg_get_constraintdef(oid) = 'PRIMARY KEY (correlation_id, policy_scope)'
    ) OR (SELECT count(*) FROM pg_constraint WHERE conrelid = to_regclass(binding)
          AND contype = 'f' AND convalidated AND confrelid IN (
              'forge_kernel.orchestrations'::regclass, 'forge_kernel.frozen_policies'::regclass
          )) <> 3
    OR NOT EXISTS (
        SELECT FROM pg_policy WHERE polrelid = to_regclass(binding)
           AND polname = 'orchestration_stage_policy_binding_scope'
           AND polcmd = '*' AND polpermissive AND polroles = ARRAY[0::oid]
           AND pg_get_expr(polqual, polrelid) LIKE '%o.correlation_id = orchestration_stage_policy_bindings.correlation_id%'
           AND polwithcheck IS NULL
    ) OR (SELECT count(*) FROM pg_policy WHERE polrelid = to_regclass(binding)) <> 1 THEN
        RAISE EXCEPTION 'M96 stage policy binding relation drift';
    END IF;

    FOR expected IN SELECT * FROM (VALUES
        (binding, 'orchestration_stage_policy_bindings_immutable',
            'forge_kernel._reject_stage_policy_binding_mutation()', 58),
        ('forge_kernel.orchestrations', 'bind_admitted_stage_policies',
            'forge_kernel._bind_admitted_stage_policies()', 5),
        ('forge_kernel.frozen_policies', 'protect_frozen_stage_policy',
            'forge_kernel._protect_frozen_stage_policy()', 31)
    ) AS expected(relation, trigger_name, signature, trigger_type) LOOP
        IF NOT EXISTS (
            SELECT FROM pg_trigger
             WHERE tgrelid = to_regclass(expected.relation)
               AND tgname = expected.trigger_name AND tgenabled = 'O'
               AND tgfoid = to_regprocedure(expected.signature)
               AND tgtype = expected.trigger_type
        ) THEN
            RAISE EXCEPTION 'M96 trigger drift: %', expected.trigger_name;
        END IF;
    END LOOP;

    IF EXISTS (
        SELECT FROM pg_class c CROSS JOIN LATERAL aclexplode(c.relacl) a
         WHERE c.oid IN (to_regclass(binding), 'forge_kernel.stage_policy_defaults'::regclass)
           AND a.grantee <> 'forge_agent_owner'::regrole
           AND (
               c.oid <> to_regclass(binding) OR a.privilege_type <> 'SELECT' OR a.is_grantable
               OR a.grantee NOT IN ('forge_agent'::regrole, 'forge_coding_reconciler'::regrole,
                                    'forge_pg_proxy'::regrole)
           )
    ) OR NOT (
        has_table_privilege('forge_agent', binding, 'SELECT')
        AND has_table_privilege('forge_coding_reconciler', binding, 'SELECT')
        AND has_table_privilege('forge_pg_proxy', binding, 'SELECT')
    ) THEN
        RAISE EXCEPTION 'M96 stage policy ACL drift';
    END IF;
END;
$verify_m96$;
