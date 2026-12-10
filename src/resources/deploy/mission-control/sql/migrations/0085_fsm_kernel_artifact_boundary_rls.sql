-- Migration 0085: Enforce visibility_boundary isolation on forge_kernel.artifacts via RLS
-- and index forge_kernel.sub_events(artifact_sha256, correlation_id) for scoped artifact reads.
--
-- Migrations 0083 and 0084 remain untouched.

CREATE INDEX IF NOT EXISTS sub_events_artifact_sha256_idx
    ON forge_kernel.sub_events (artifact_sha256, correlation_id)
    WHERE artifact_sha256 IS NOT NULL;

ALTER TABLE forge_kernel.artifacts ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS artifacts_boundary_select ON forge_kernel.artifacts;
CREATE POLICY artifacts_boundary_select ON forge_kernel.artifacts
    FOR SELECT
    USING (
        EXISTS (
            SELECT 1
              FROM forge_kernel.sub_events se
              JOIN forge_kernel.orchestrations o
                ON o.correlation_id = se.correlation_id
             WHERE se.artifact_sha256 = artifacts.sha256
               AND o.owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
               AND (
                   pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
                   OR (
                       pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                       AND o.visibility_boundary = 'external'
                   )
               )
        )
    );

DROP POLICY IF EXISTS artifacts_scoped_insert ON forge_kernel.artifacts;
CREATE POLICY artifacts_scoped_insert ON forge_kernel.artifacts
    FOR INSERT
    WITH CHECK (
        pg_catalog.btrim(COALESCE(pg_catalog.current_setting('forge.kernel_owner', true), '')) <> ''
        AND pg_catalog.current_setting('forge.kernel_boundary', true) IN ('internal', 'external')
    );
