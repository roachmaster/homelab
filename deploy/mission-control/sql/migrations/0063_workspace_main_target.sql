-- Both native and external publication insert the post-merge verification in
-- the transaction that accepts the observed merge. Retain its latest target
-- even when no proxy is connected. The original receipts remain in M28.
CREATE TABLE forge_agent.workspace_main_target (
    owner_id text NOT NULL,
    project_alias text NOT NULL,
    post_merge_id uuid NOT NULL REFERENCES forge_agent.post_merge_verifications,
    sequence bigint NOT NULL CHECK (sequence > 0),
    revision text NOT NULL CHECK (revision ~ '^[0-9a-f]{40}$'),
    PRIMARY KEY (owner_id, project_alias)
);
ALTER TABLE forge_agent.workspace_main_target ENABLE ROW LEVEL SECURITY;
CREATE POLICY workspace_target_owner ON forge_agent.workspace_main_target
    FOR SELECT TO forge_agent USING (owner_id = current_setting('forge.coding_owner', true));
REVOKE ALL ON forge_agent.workspace_main_target FROM PUBLIC;
GRANT SELECT ON forge_agent.workspace_main_target TO forge_agent;

CREATE FUNCTION forge_agent.capture_workspace_main_target()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$
BEGIN
    INSERT INTO forge_agent.workspace_main_target AS current_target
        (owner_id, project_alias, post_merge_id, sequence, revision)
    SELECT NEW.owner_id, NEW.project_alias, NEW.post_merge_id,
           COALESCE(MAX((workspace.state->'desired'->>'sequence')::bigint), 0) + 1, NEW.merge_commit
      FROM forge_agent.workspace_sync workspace
     WHERE workspace.owner_id = NEW.owner_id AND workspace.project_alias = NEW.project_alias
    ON CONFLICT (owner_id, project_alias) DO UPDATE
       SET revision = EXCLUDED.revision, post_merge_id = EXCLUDED.post_merge_id,
           sequence = GREATEST(current_target.sequence + 1, EXCLUDED.sequence)
     WHERE current_target.revision <> EXCLUDED.revision;
    RETURN NEW;
END;
$fn$;
REVOKE ALL ON FUNCTION forge_agent.capture_workspace_main_target() FROM PUBLIC;

CREATE TRIGGER capture_workspace_main_target AFTER INSERT ON forge_agent.post_merge_verifications
    FOR EACH ROW EXECUTE FUNCTION forge_agent.capture_workspace_main_target();
