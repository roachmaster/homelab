-- Migration 0084: Enforce visibility_boundary isolation on forge_kernel.outbox RLS
-- and mirror the nonblank UsageMetrics.model codec invariant on forge_kernel.sub_events.
--
-- Migration 0083 is already merged and remains untouched.

DROP POLICY IF EXISTS outbox_owner_isolation ON forge_kernel.outbox;

CREATE POLICY outbox_boundary_isolation ON forge_kernel.outbox
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND EXISTS (
            SELECT 1
              FROM forge_kernel.orchestrations o
             WHERE o.correlation_id = outbox.correlation_id
               AND o.owner_id = outbox.owner_id
               AND (
                   pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
                   OR (
                       pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                       AND o.visibility_boundary = 'external'
                   )
               )
        )
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND EXISTS (
            SELECT 1
              FROM forge_kernel.orchestrations o
             WHERE o.correlation_id = outbox.correlation_id
               AND o.owner_id = outbox.owner_id
               AND (
                   pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
                   OR (
                       pg_catalog.current_setting('forge.kernel_boundary', true) = 'external'
                       AND o.visibility_boundary = 'external'
                   )
               )
        )
    );

ALTER TABLE forge_kernel.sub_events
    ADD CONSTRAINT sub_events_usage_model_nonblank_check
    CHECK (
        payload->'usage' IS NULL
        OR pg_catalog.jsonb_typeof(payload->'usage') = 'null'
        OR (
            pg_catalog.jsonb_typeof(payload->'usage') = 'object'
            AND pg_catalog.jsonb_typeof(payload->'usage'->'model') = 'string'
            AND pg_catalog.btrim(payload->'usage'->>'model', E' \t\n\r') <> ''
        )
    );
