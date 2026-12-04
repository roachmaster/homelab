DO $verify$
BEGIN
    IF NOT (
        SELECT relrowsecurity AND relowner = 'forge_agent_owner'::regrole
        FROM pg_class WHERE oid = 'forge_agent.workspace_sync'::regclass
    ) OR NOT has_table_privilege('forge_agent', 'forge_agent.workspace_sync', 'SELECT')
      OR NOT has_table_privilege('forge_agent', 'forge_agent.workspace_sync', 'INSERT')
      OR NOT has_column_privilege('forge_agent', 'forge_agent.workspace_sync', 'state', 'UPDATE')
      OR has_column_privilege('forge_agent', 'forge_agent.workspace_sync', 'claim', 'UPDATE')
      OR has_table_privilege('forge_agent', 'forge_agent.workspace_sync', 'DELETE')
      OR has_any_column_privilege('forge_coding_worker', 'forge_agent.workspace_sync', 'SELECT,INSERT,UPDATE')
    THEN
        RAISE EXCEPTION 'Workspace sync ownership or privileges diverged';
    END IF;
END
$verify$;
