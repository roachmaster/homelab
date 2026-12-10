-- Additive Slice 1 FSM Event-Store Kernel (`forge_kernel`):
--   1. Reference authority tables (`frozen_policies`, `principals`, `capability_grants`).
--   2. Four-table immutable event-store kernel (`orchestrations`, `artifacts`, `sub_events`, `outbox`).
--   3. Fail-closed Row-Level Security (RLS) isolating `owner_id` and `visibility_boundary`
--      (`internal` vs `external`) without a parallel external-mirror schema.
--   4. Least-privilege ACLs keeping `sub_events` and `artifacts` strictly INSERT-only
--      (zero UPDATE or DELETE grants for runtime roles, zero PUBLIC or muse_events access).

CREATE SCHEMA forge_kernel;
REVOKE ALL ON SCHEMA forge_kernel FROM PUBLIC;

-- 1. Content-addressed frozen policy snapshots.
CREATE TABLE forge_kernel.frozen_policies (
    policy_digest text PRIMARY KEY CHECK (policy_digest ~ '^[0-9a-f]{64}$'),
    policy_kind   text NOT NULL CHECK (policy_kind ~ '^[a-z][a-z0-9_.-]{1,63}$'),
    spec          jsonb NOT NULL
                  CHECK (pg_catalog.jsonb_typeof(spec) = 'object'
                     AND pg_catalog.octet_length(spec::text) <= 65536),
    created_at    timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);

-- 2. Authenticated runtime principals (internal workers, reconcilers, external agents, operators).
CREATE TABLE forge_kernel.principals (
    principal_id        text PRIMARY KEY CHECK (principal_id ~ '^[A-Za-z0-9_.:/-]{1,128}$'),
    principal_kind      text NOT NULL CHECK (principal_kind IN ('owner', 'worker', 'reviewer', 'ci', 'external_agent')),
    owner_id            text NOT NULL CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128 AND pg_catalog.btrim(owner_id) <> ''),
    visibility_boundary text NOT NULL DEFAULT 'internal'
                        CHECK (visibility_boundary IN ('internal', 'external')),
    active              boolean NOT NULL DEFAULT true,
    created_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    updated_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);

-- 3. Unified capability grants (replaces scattered per-feature *_grants tables).
CREATE TABLE forge_kernel.capability_grants (
    grant_id            uuid PRIMARY KEY,
    principal_id        text NOT NULL REFERENCES forge_kernel.principals (principal_id),
    owner_id            text NOT NULL CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128 AND pg_catalog.btrim(owner_id) <> ''),
    project_alias       text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    capability          text NOT NULL CHECK (capability ~ '^[a-z][a-z0-9_.:/-]{1,95}$'),
    visibility_boundary text NOT NULL DEFAULT 'internal'
                        CHECK (visibility_boundary IN ('internal', 'external')),
    expires_at          timestamptz,
    revoked_at          timestamptz,
    created_at          timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    UNIQUE (principal_id, owner_id, project_alias, capability)
);

-- 4. Orchestration FSM Head, Optimistic Version Fence, and SKIP LOCKED Lease State.
CREATE TABLE forge_kernel.orchestrations (
    correlation_id        uuid PRIMARY KEY,
    parent_correlation_id uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    owner_id              text NOT NULL
                          CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128 AND pg_catalog.btrim(owner_id) <> ''),
    project_alias         text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    lifecycle_kind        text NOT NULL
                          CHECK (lifecycle_kind IN ('coding_task', 'peer_review', 'ci_gate', 'release_promotion', 'gpu_inference')),
    visibility_boundary   text NOT NULL DEFAULT 'internal'
                          CHECK (visibility_boundary IN ('internal', 'external')),
    current_stage         text NOT NULL CHECK (current_stage ~ '^[a-z][a-z0-9_.-]{0,63}$'),
    status                text NOT NULL
                          CHECK (status IN ('queued', 'leased', 'blocked', 'succeeded', 'failed', 'cancelled', 'escalated')),
    assigned_queue        text CHECK (assigned_queue IS NULL OR assigned_queue ~ '^[A-Za-z0-9_.:/-]{1,96}$'),
    lease_holder          text CHECK (lease_holder IS NULL OR pg_catalog.octet_length(lease_holder) BETWEEN 1 AND 128),
    lease_token           uuid,
    lease_expires_at      timestamptz,
    version               bigint NOT NULL DEFAULT 1 CHECK (version >= 1),
    last_seq              bigint NOT NULL DEFAULT 1 CHECK (last_seq >= 1),
    policy_digest         text REFERENCES forge_kernel.frozen_policies (policy_digest),
    overview              jsonb NOT NULL DEFAULT '{}'::jsonb
                          CHECK (pg_catalog.jsonb_typeof(overview) = 'object'
                             AND pg_catalog.octet_length(overview::text) <= 32768),
    created_at            timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    updated_at            timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    completed_at          timestamptz,
    CHECK ((status IN ('succeeded', 'failed', 'cancelled', 'escalated')) = (completed_at IS NOT NULL)),
    CHECK (
        (status = 'leased'
         AND assigned_queue IS NOT NULL
         AND lease_holder IS NOT NULL
         AND lease_token IS NOT NULL
         AND lease_expires_at IS NOT NULL)
        OR (status <> 'leased'
            AND lease_holder IS NULL
            AND lease_token IS NULL
            AND lease_expires_at IS NULL)
    ),
    CHECK (
        status NOT IN ('succeeded', 'failed', 'cancelled', 'escalated')
        OR assigned_queue IS NULL
    )
);

CREATE INDEX orchestrations_claimable_idx
    ON forge_kernel.orchestrations (owner_id, assigned_queue, lease_expires_at, updated_at, correlation_id)
    WHERE status IN ('queued', 'leased') AND assigned_queue IS NOT NULL;

CREATE INDEX orchestrations_parent_idx
    ON forge_kernel.orchestrations (parent_correlation_id)
    WHERE parent_correlation_id IS NOT NULL;

CREATE INDEX orchestrations_owner_project_status_idx
    ON forge_kernel.orchestrations (owner_id, project_alias, lifecycle_kind, status, updated_at DESC);

-- 5. Content-Addressed Immutable Artifacts (keeps >64 KiB diffs/logs out of sub_events TOAST).
CREATE TABLE forge_kernel.artifacts (
    sha256     text PRIMARY KEY CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    media_type text NOT NULL CHECK (pg_catalog.octet_length(media_type) BETWEEN 1 AND 128),
    byte_len   integer NOT NULL CHECK (byte_len >= 0 AND byte_len <= 16777216),
    body       bytea NOT NULL CHECK (pg_catalog.octet_length(body) = byte_len),
    created_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);

-- 6. Strictly Append-Only FSM Sub-Event Stream (starting | stage | terminal).
CREATE TABLE forge_kernel.sub_events (
    correlation_id  uuid NOT NULL REFERENCES forge_kernel.orchestrations (correlation_id),
    seq             bigint NOT NULL CHECK (seq >= 1),
    sub_event_id    uuid NOT NULL UNIQUE,
    node_role       text NOT NULL CHECK (node_role IN ('starting', 'stage', 'terminal')),
    node_kind       text NOT NULL CHECK (node_kind ~ '^[a-z][a-z0-9_.-]{1,63}$'),
    node_name       text NOT NULL CHECK (node_name ~ '^[A-Za-z0-9_.:/-]{1,96}$'),
    actor_id        text NOT NULL CHECK (pg_catalog.octet_length(actor_id) BETWEEN 1 AND 128 AND pg_catalog.btrim(actor_id) <> ''),
    idempotency_key text NOT NULL CHECK (idempotency_key ~ '^[A-Za-z0-9_.:/-]{1,128}$'),
    causation_ids   uuid[] NOT NULL DEFAULT '{}'::uuid[],
    artifact_sha256 text REFERENCES forge_kernel.artifacts (sha256),
    payload         jsonb NOT NULL DEFAULT '{}'::jsonb
                    CHECK (pg_catalog.jsonb_typeof(payload) = 'object'
                       AND pg_catalog.octet_length(payload::text) <= 65536),
    created_at      timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    PRIMARY KEY (correlation_id, seq),
    UNIQUE (correlation_id, idempotency_key),
    CHECK ((seq = 1) = (node_role = 'starting'))
);

CREATE INDEX sub_events_terminal_kind_created_idx
    ON forge_kernel.sub_events (node_kind, created_at DESC)
    WHERE node_role = 'terminal';

-- 7. Ephemeral Transactional Outbox for NATS JetStream Wakeups (prunable without mutating sub_events).
CREATE TABLE forge_kernel.outbox (
    outbox_seq     bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner_id       text NOT NULL CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128 AND pg_catalog.btrim(owner_id) <> ''),
    correlation_id uuid NOT NULL REFERENCES forge_kernel.orchestrations (correlation_id),
    sub_event_id   uuid NOT NULL REFERENCES forge_kernel.sub_events (sub_event_id),
    stream_name    text NOT NULL CHECK (stream_name ~ '^[A-Za-z0-9_.-]{1,64}$'),
    subject        text NOT NULL CHECK (subject ~ '^[A-Za-z0-9_.-]{1,128}$'),
    payload        jsonb NOT NULL
                   CHECK (pg_catalog.jsonb_typeof(payload) = 'object'
                      AND pg_catalog.octet_length(payload::text) <= 32768),
    relay_session  uuid,
    reserved_until timestamptz,
    confirmed_at   timestamptz,
    created_at     timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);

CREATE INDEX outbox_pending_idx
    ON forge_kernel.outbox (owner_id, outbox_seq)
    WHERE confirmed_at IS NULL;

-- Fail-closed Row-Level Security isolating owner_id and internal/external visibility boundaries.
ALTER TABLE forge_kernel.orchestrations ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.sub_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.outbox ENABLE ROW LEVEL SECURITY;

CREATE POLICY orchestrations_boundary_isolation ON forge_kernel.orchestrations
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

CREATE POLICY sub_events_boundary_isolation ON forge_kernel.sub_events
    USING (
        EXISTS (
            SELECT 1
              FROM forge_kernel.orchestrations o
             WHERE o.correlation_id = sub_events.correlation_id
        )
    )
    WITH CHECK (
        EXISTS (
            SELECT 1
              FROM forge_kernel.orchestrations o
             WHERE o.correlation_id = sub_events.correlation_id
        )
    );

CREATE POLICY outbox_owner_isolation ON forge_kernel.outbox
    USING (owner_id = pg_catalog.current_setting('forge.kernel_owner', true))
    WITH CHECK (owner_id = pg_catalog.current_setting('forge.kernel_owner', true));

-- Lock down PUBLIC and optional external reader roles before granting narrow runtime privileges.
REVOKE ALL ON ALL TABLES IN SCHEMA forge_kernel FROM PUBLIC;
REVOKE ALL ON ALL SEQUENCES IN SCHEMA forge_kernel FROM PUBLIC;

DO $acl$
BEGIN
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'muse_events') THEN
        REVOKE ALL ON SCHEMA forge_kernel FROM muse_events;
        REVOKE ALL ON ALL TABLES IN SCHEMA forge_kernel FROM muse_events;
        REVOKE ALL ON ALL SEQUENCES IN SCHEMA forge_kernel FROM muse_events;
    END IF;
END;
$acl$;

GRANT USAGE ON SCHEMA forge_kernel
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_event_relay, forge_pg_proxy;

GRANT SELECT ON forge_kernel.frozen_policies, forge_kernel.principals, forge_kernel.capability_grants
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT INSERT, UPDATE ON forge_kernel.frozen_policies, forge_kernel.principals, forge_kernel.capability_grants
    TO forge_agent, forge_pg_proxy;

-- orchestrations allows SELECT, INSERT, UPDATE only (zero DELETE).
GRANT SELECT, INSERT, UPDATE ON forge_kernel.orchestrations
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT SELECT ON forge_kernel.orchestrations TO forge_event_relay;

-- sub_events and artifacts are strictly INSERT-only for all runtime roles (zero UPDATE, zero DELETE).
GRANT SELECT, INSERT ON forge_kernel.artifacts, forge_kernel.sub_events
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT SELECT ON forge_kernel.sub_events TO forge_event_relay;

-- outbox is INSERTed by writers in-transaction and reserved/confirmed/pruned by forge_event_relay.
GRANT SELECT, INSERT ON forge_kernel.outbox
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy;
GRANT SELECT, UPDATE, DELETE ON forge_kernel.outbox
    TO forge_event_relay;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA forge_kernel
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_gpu_worker, forge_pg_proxy, forge_event_relay;
