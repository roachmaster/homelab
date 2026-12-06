-- One ownership row binds all writers for an assigned claim.
CREATE TABLE forge_agent.workspace_sync (
    owner_id text NOT NULL,
    project_alias text NOT NULL,
    agent text NOT NULL,
    namespace text NOT NULL,
    claim text NOT NULL,
    state jsonb NOT NULL CHECK (jsonb_typeof(state) = 'object'),
    PRIMARY KEY (owner_id, project_alias, agent),
    UNIQUE (namespace, claim)
);

ALTER TABLE forge_agent.workspace_sync ENABLE ROW LEVEL SECURITY;
CREATE POLICY workspace_sync_owner ON forge_agent.workspace_sync
    FOR ALL TO forge_agent
    USING (owner_id = current_setting('forge.coding_owner', true))
    WITH CHECK (owner_id = current_setting('forge.coding_owner', true));

REVOKE ALL ON forge_agent.workspace_sync FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE (state) ON forge_agent.workspace_sync TO forge_agent;
