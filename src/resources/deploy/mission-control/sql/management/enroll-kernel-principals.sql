-- Idempotent production enrollment for `forge_kernel.{principals, capability_grants, frozen_policies}`.
--
-- Runs strictly inside a `forge_agent_owner` management transaction (after M96,
-- runtime DB roles hold SELECT-only access on `principals` and `capability_grants`).
-- Parameterized by psql variables `forge_owner` (default `mission-control`) and
-- `forge_project` (default `homelab`). Re-running produces zero row drift.

\set ON_ERROR_STOP on

\if :{?forge_owner}
\else
\set forge_owner 'mission-control'
\endif
\if :{?forge_project}
\else
\set forge_project 'homelab'
\endif

BEGIN;

DO $guard$
BEGIN
    IF current_user <> 'forge_agent_owner' THEN
        RAISE EXCEPTION 'enroll-kernel-principals.sql must run as forge_agent_owner (current_user=%)', current_user
            USING ERRCODE = '42501';
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM forge_agent.schema_migrations
         WHERE version = 83 AND name = 'fsm_event_kernel'
    ) THEN
        RAISE EXCEPTION 'migration 0083 (fsm_event_kernel) must be applied before kernel enrollment';
    END IF;
    IF NOT EXISTS (
        SELECT FROM forge_agent.schema_migrations
         WHERE version = 96 AND name = 'stage_scoped_policy_binding'
    ) OR pg_catalog.to_regrole('forge_ci_verifier') IS NULL THEN
        RAISE EXCEPTION 'Stage-1 enrollment requires migration 0096 and the provisioned forge_ci_verifier login';
    END IF;
END;
$guard$;

-- 1. Canonical production principals derived from service actor_ids in source.
WITH desired_principals (principal_id, principal_kind, owner_id, visibility_boundary) AS (
    VALUES
        -- Owner & operator actors
        (:'forge_owner',              'owner',          :'forge_owner', 'internal'),
        ('operator',                  'owner',          :'forge_owner', 'internal'),
        -- External Drive packet & Mac node actors
        ('mcp.drive_packet',          'external_agent', :'forge_owner', 'external'),
        ('mac.worker.mac-mini-drive-01', 'external_agent', :'forge_owner', 'external'),
        ('forge_mac_node',            'external_agent', :'forge_owner', 'external'),
        -- CI, GitHub ingress/observer, branch guardian, and release actors
        ('forge_github_observer',     'ci',             :'forge_owner', 'internal'),
        ('forge_branch_guardian',     'ci',             :'forge_owner', 'internal'),
        ('forge-ci-verifier',         'ci',             :'forge_owner', 'internal'),
        ('forge_release_publisher',   'ci',             :'forge_owner', 'internal'),
        ('forge_service_stager',      'ci',             :'forge_owner', 'internal'),
        -- Internal runner, relay, workspace supervisor, and coding/GPU workers
        ('forge_agent',               'worker',         :'forge_owner', 'internal'),
        ('forge_event_relay',         'worker',         :'forge_owner', 'internal'),
        ('forge_workspace_supervisor','worker',         :'forge_owner', 'internal'),
        ('forge-ws-agy',              'worker',         :'forge_owner', 'internal'),
        ('forge-ws-codex',            'worker',         :'forge_owner', 'internal'),
        ('forge-ws-grok',             'worker',         :'forge_owner', 'internal'),
        ('forge-ws-muse',             'worker',         :'forge_owner', 'internal'),
        ('forge_coding_worker',       'worker',         :'forge_owner', 'internal'),
        ('forge_coding_worker:agy',   'worker',         :'forge_owner', 'internal'),
        ('forge_coding_worker:codex', 'worker',         :'forge_owner', 'internal'),
        ('forge_coding_worker:grok',  'worker',         :'forge_owner', 'internal'),
        ('forge_coding_worker:muse',  'worker',         :'forge_owner', 'internal'),
        ('forge_coding_reconciler',   'worker',         :'forge_owner', 'internal'),
        ('forge_gpu_worker',          'worker',         :'forge_owner', 'internal'),
        -- Independent peer review actor
        ('forge_reviewer',            'reviewer',       :'forge_owner', 'internal')
)
INSERT INTO forge_kernel.principals (
    principal_id, principal_kind, owner_id, visibility_boundary, active
)
SELECT principal_id, principal_kind, owner_id, visibility_boundary, true
  FROM desired_principals
ON CONFLICT (principal_id) DO UPDATE
   SET principal_kind      = EXCLUDED.principal_kind,
       owner_id            = EXCLUDED.owner_id,
       visibility_boundary = EXCLUDED.visibility_boundary,
       active              = true,
       updated_at          = pg_catalog.clock_timestamp()
 WHERE forge_kernel.principals.principal_kind      IS DISTINCT FROM EXCLUDED.principal_kind
    OR forge_kernel.principals.owner_id            IS DISTINCT FROM EXCLUDED.owner_id
    OR forge_kernel.principals.visibility_boundary IS DISTINCT FROM EXCLUDED.visibility_boundary
    OR forge_kernel.principals.active              IS DISTINCT FROM true;

-- 2. Scoped capability grants matching each service's admitted destinations.
WITH desired_grants (principal_id, capability, visibility_boundary) AS (
    VALUES
        -- Owner & runner admission
        (:'forge_owner',               'kernel.orchestration.start', 'internal'),
        (:'forge_owner',               'drive.packet.notify',        'internal'),
        ('operator',                   'kernel.orchestration.start', 'internal'),
        ('forge_agent',                'kernel.orchestration.start', 'internal'),
        -- External Drive packet ingress & Mac worker settlement
        ('mcp.drive_packet',           'drive.packet.notify',        'external'),
        ('mac.worker.mac-mini-drive-01','drive.packet.claim',        'external'),
        ('mac.worker.mac-mini-drive-01','drive.packet.settle',       'external'),
        ('forge_mac_node',             'release.artifact.fetch',     'external'),
        -- GitHub ingress / observer
        ('forge_github_observer',      'git.github.event.ingest',    'internal'),
        -- Branch guardian (main / rc / release) & Order-3 rc-smoke
        ('forge_branch_guardian',      'guardian.turn.claim',        'internal'),
        ('forge_branch_guardian',      'guardian.turn.settle',       'internal'),
        ('forge_branch_guardian',      'guardian.rc_smoke.run',      'internal'),
        -- Release publication & owned-PVC stager
        ('forge_release_publisher',    'release.manifest.publish',   'internal'),
        ('forge_service_stager',       'release.service.restart',    'internal'),
        ('forge-ci-verifier',          'ci.verify.execute',          'internal'),
        -- Outbox relay & workspace supervisor/writers
        ('forge_event_relay',          'outbox.relay.drain',         'internal'),
        ('forge_workspace_supervisor', 'workspace.branch.publish',   'internal'),
        ('forge-ws-agy',               'workspace.branch.publish',   'internal'),
        ('forge-ws-codex',             'workspace.branch.publish',   'internal'),
        ('forge-ws-grok',              'workspace.branch.publish',   'internal'),
        ('forge-ws-muse',              'workspace.branch.publish',   'internal'),
        -- Coding workers (shared + per-agent DLQ & execution)
        ('forge_coding_worker',        'defect.dlq.claim',           'internal'),
        ('forge_coding_worker',        'defect.dlq.settle',          'internal'),
        ('forge_coding_worker',        'coding.task.execute',        'internal'),
        ('forge_coding_worker:agy',    'defect.dlq.claim',           'internal'),
        ('forge_coding_worker:agy',    'defect.dlq.settle',          'internal'),
        ('forge_coding_worker:codex',  'defect.dlq.claim',           'internal'),
        ('forge_coding_worker:codex',  'defect.dlq.settle',          'internal'),
        ('forge_coding_worker:grok',   'defect.dlq.claim',           'internal'),
        ('forge_coding_worker:grok',   'defect.dlq.settle',          'internal'),
        ('forge_coding_worker:muse',   'defect.dlq.claim',           'internal'),
        ('forge_coding_worker:muse',   'defect.dlq.settle',          'internal'),
        ('forge_coding_reconciler',    'coding.task.reconcile',      'internal'),
        ('forge_gpu_worker',           'gpu.inference.execute',      'internal'),
        ('forge_reviewer',             'peer.review.execute',        'internal')
)
INSERT INTO forge_kernel.capability_grants (
    grant_id, principal_id, owner_id, project_alias, capability, visibility_boundary
)
SELECT pg_catalog.md5(
           principal_id || ':' || :'forge_owner' || ':' || :'forge_project' || ':' || capability
       )::uuid,
       principal_id,
       :'forge_owner',
       :'forge_project',
       capability,
       visibility_boundary
  FROM desired_grants
ON CONFLICT (principal_id, owner_id, project_alias, capability) DO UPDATE
   SET visibility_boundary = EXCLUDED.visibility_boundary,
       revoked_at          = NULL,
       expires_at          = NULL
 WHERE forge_kernel.capability_grants.visibility_boundary IS DISTINCT FROM EXCLUDED.visibility_boundary
    OR forge_kernel.capability_grants.revoked_at IS NOT NULL
    OR forge_kernel.capability_grants.expires_at IS NOT NULL;

-- 3. Canonical baseline frozen policy snapshots (content-addressed, idempotent).
WITH desired_policies (policy_kind, spec) AS (
    VALUES
        (
            'workflow_roles',
            pg_catalog.jsonb_build_object(
                'compatibility', 'forge-frozen-workflow-roles-v1',
                'owner_scope', :'forge_owner',
                'review_required', true,
                'schema_version', 1
            )
        ),
        (
            'branch_guardian',
            '{"main":{"order":2,"rewind_mode":"tree_exact_revert_commit"},"rc":{"order":3,"rewind_mode":"compare_and_swap_reset"},"release":{"order":4,"rewind_mode":"fast_forward_receipt_only"},"schema_version":1}'::jsonb
        )
)
INSERT INTO forge_kernel.frozen_policies (policy_digest, policy_kind, spec)
SELECT pg_catalog.encode(
           pg_catalog.sha256(pg_catalog.convert_to(spec::text, 'UTF8')),
           'hex'
       ),
       policy_kind,
       spec
  FROM desired_policies
ON CONFLICT (policy_digest) DO NOTHING;

-- Select the Stage-1 policy for subsequent admissions in this owner/project.
-- The compact policy document uses the same key order as the Rust codec.
WITH policy(spec) AS (
    VALUES ('{"component_test_report":{"execution_profile":"stage1","suite":"component","verifier":"forge-ci-verifier"},"policy_version":"stage1-1","schema_version":1,"unit_test_run":{"execution_profile":"stage1","suite":"unit","verifier":"forge-ci-verifier"}}'::text)
), frozen AS (
    INSERT INTO forge_kernel.frozen_policies (policy_digest, policy_kind, spec)
    SELECT pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(spec, 'UTF8')), 'hex'),
           'stage1_feature_merge', spec::jsonb
      FROM policy
    ON CONFLICT (policy_digest) DO NOTHING
)
INSERT INTO forge_kernel.stage_policy_defaults (owner_id, project_alias, policy_scope, policy_digest)
SELECT :'forge_owner', :'forge_project', 'stage1_feature_merge',
       pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(spec, 'UTF8')), 'hex')
  FROM policy
ON CONFLICT (owner_id, project_alias, policy_scope) DO UPDATE
   SET policy_digest = EXCLUDED.policy_digest
 WHERE forge_kernel.stage_policy_defaults.policy_digest IS DISTINCT FROM EXCLUDED.policy_digest;

SELECT pg_catalog.set_config('forge.kernel_owner', :'forge_owner', true),
       pg_catalog.set_config('forge.kernel_boundary', 'internal', true);

INSERT INTO forge_kernel.principal_session_bindings
    (db_role, principal_id, owner_id, visibility_boundary, active)
VALUES ('forge_ci_verifier', 'forge-ci-verifier', :'forge_owner', 'internal', true)
ON CONFLICT (db_role) DO UPDATE
   SET active = true, updated_at = pg_catalog.clock_timestamp()
 WHERE forge_kernel.principal_session_bindings.principal_id = EXCLUDED.principal_id
   AND forge_kernel.principal_session_bindings.owner_id = EXCLUDED.owner_id
   AND forge_kernel.principal_session_bindings.visibility_boundary = EXCLUDED.visibility_boundary
   AND NOT forge_kernel.principal_session_bindings.active;

DO $verify_enrollment$
BEGIN
    IF NOT EXISTS (
        SELECT FROM forge_kernel.principal_session_bindings b
          JOIN forge_kernel.principals p USING (principal_id, owner_id)
         WHERE b.db_role = 'forge_ci_verifier'
           AND b.principal_id = 'forge-ci-verifier'
           AND b.visibility_boundary = 'internal'
           AND b.active
    ) THEN
        RAISE EXCEPTION 'Dedicated Stage-1 verifier login has an incompatible principal binding';
    END IF;
END;
$verify_enrollment$;

COMMIT;
