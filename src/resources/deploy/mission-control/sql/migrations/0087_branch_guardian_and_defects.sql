-- Migration 0087: Shared Branch Guardian anchors, Defect DLQ ledger, and lifecycle kinds.

ALTER TABLE forge_kernel.orchestrations
    DROP CONSTRAINT orchestrations_lifecycle_kind_check,
    ADD CONSTRAINT orchestrations_lifecycle_kind_check
        CHECK (lifecycle_kind IN (
            'coding_task',
            'peer_review',
            'ci_gate',
            'branch_guardian',
            'defect_repair',
            'release_promotion',
            'gpu_inference'
        ));

CREATE TABLE forge_kernel.branch_anchors (
    owner_id                text NOT NULL
                            CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(owner_id) <> ''),
    project_alias           text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    branch_tier             text NOT NULL CHECK (branch_tier IN ('main', 'rc', 'release')),
    ref_name                text NOT NULL
                            CHECK (ref_name IN ('refs/heads/main', 'refs/heads/rc', 'refs/heads/release')),
    healthy_oid             text NOT NULL CHECK (healthy_oid ~ '^[0-9a-f]{40}$'),
    healthy_tree_sha        text NOT NULL CHECK (healthy_tree_sha ~ '^[0-9a-f]{40}$'),
    healthy_receipt_sha256  text REFERENCES forge_kernel.artifacts (sha256),
    anchor_epoch            bigint NOT NULL DEFAULT 1 CHECK (anchor_epoch >= 1),
    active_turn_id          uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    active_candidate_oid    text CHECK (active_candidate_oid IS NULL OR active_candidate_oid ~ '^[0-9a-f]{40}$'),
    last_action             text NOT NULL DEFAULT 'initialized'
                            CHECK (last_action IN ('initialized', 'promoted', 'rewound', 'excised_rollback')),
    updated_at              timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    PRIMARY KEY (owner_id, project_alias, branch_tier),
    UNIQUE (owner_id, project_alias, ref_name),
    CHECK ((branch_tier = 'main'    AND ref_name = 'refs/heads/main')
        OR (branch_tier = 'rc'      AND ref_name = 'refs/heads/rc')
        OR (branch_tier = 'release' AND ref_name = 'refs/heads/release')),
    CHECK ((active_turn_id IS NULL) = (active_candidate_oid IS NULL))
);

CREATE TABLE forge_kernel.branch_defects (
    defect_id               uuid PRIMARY KEY,
    owner_id                text NOT NULL
                            CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(owner_id) <> ''),
    project_alias           text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    guardian_turn_id        uuid NOT NULL REFERENCES forge_kernel.orchestrations (correlation_id),
    excise_turn_id          uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    failed_tier             text NOT NULL CHECK (failed_tier IN ('main', 'rc')),
    required_order          smallint NOT NULL CHECK (required_order IN (2, 3)),
    healthy_anchor_oid      text NOT NULL CHECK (healthy_anchor_oid ~ '^[0-9a-f]{40}$'),
    healthy_tree_sha        text NOT NULL CHECK (healthy_tree_sha ~ '^[0-9a-f]{40}$'),
    culprit_oid             text NOT NULL CHECK (culprit_oid ~ '^[0-9a-f]{40}$'),
    author_agent            text NOT NULL CHECK (author_agent IN ('agy', 'codex', 'grok', 'muse')),
    source_branch           text NOT NULL CHECK (source_branch ~ '^refs/heads/feature/(agy|codex|grok|muse)$'),
    repro_target            text NOT NULL CHECK (pg_catalog.octet_length(repro_target) BETWEEN 1 AND 256),
    failure_summary         text NOT NULL CHECK (pg_catalog.octet_length(failure_summary) BETWEEN 1 AND 4096),
    failure_artifact_sha256 text NOT NULL REFERENCES forge_kernel.artifacts (sha256),
    status                  text NOT NULL DEFAULT 'open'
                            CHECK (status IN (
                                'open',
                                'claimed',
                                'verifying_high_order',
                                'unclaimed_pool',
                                'resolved',
                                'escalated'
                            )),
    assigned_agent          text CHECK (assigned_agent IS NULL OR assigned_agent IN ('agy', 'codex', 'grok', 'muse')),
    lease_token             uuid,
    lease_expires_at        timestamptz,
    repair_attempts         smallint NOT NULL DEFAULT 0 CHECK (repair_attempts >= 0),
    max_attempts            smallint NOT NULL DEFAULT 3 CHECK (max_attempts BETWEEN 1 AND 5),
    no_progress_streak      smallint NOT NULL DEFAULT 0 CHECK (no_progress_streak BETWEEN 0 AND 2),
    last_attempt_tree_sha   text CHECK (last_attempt_tree_sha IS NULL OR last_attempt_tree_sha ~ '^[0-9a-f]{40}$'),
    resolved_by_oid         text CHECK (resolved_by_oid IS NULL OR resolved_by_oid ~ '^[0-9a-f]{40}$'),
    created_at              timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    updated_at              timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    resolved_at             timestamptz,
    UNIQUE (owner_id, project_alias, failed_tier, culprit_oid),
    CHECK ((failed_tier = 'main' AND required_order = 2)
        OR (failed_tier = 'rc'   AND required_order = 3)),
    CHECK ((status = 'resolved') = (resolved_at IS NOT NULL AND resolved_by_oid IS NOT NULL)),
    CHECK (
        (status = 'claimed' AND assigned_agent IS NOT NULL AND lease_token IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR (status <> 'claimed' AND lease_token IS NULL AND lease_expires_at IS NULL)
    )
);

CREATE INDEX branch_defects_branch_quarantine_idx
    ON forge_kernel.branch_defects (owner_id, project_alias, source_branch, required_order DESC)
    WHERE status IN ('open', 'claimed', 'verifying_high_order', 'unclaimed_pool');

CREATE INDEX branch_defects_claimable_idx
    ON forge_kernel.branch_defects (owner_id, status, assigned_agent, created_at)
    WHERE status IN ('open', 'claimed', 'unclaimed_pool');

ALTER TABLE forge_kernel.branch_anchors ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.branch_defects ENABLE ROW LEVEL SECURITY;

CREATE POLICY branch_anchors_internal_isolation ON forge_kernel.branch_anchors
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    );

CREATE POLICY branch_defects_internal_isolation ON forge_kernel.branch_defects
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    );

REVOKE ALL ON forge_kernel.branch_anchors, forge_kernel.branch_defects FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON forge_kernel.branch_anchors, forge_kernel.branch_defects
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;
