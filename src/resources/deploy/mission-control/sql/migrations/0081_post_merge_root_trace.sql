-- The ordinary native and external merge producers share this insert boundary
-- with orphan recovery. Derive the trace from the same scoped root as its FK.
CREATE FUNCTION forge_agent.post_merge_root_trace() RETURNS trigger
LANGUAGE plpgsql SECURITY INVOKER SET search_path=pg_catalog,pg_temp AS $trace$
BEGIN
    SELECT task.correlation_id INTO NEW.correlation_id
      FROM forge_agent.coding_tasks AS task
     WHERE (task.owner_id,task.project_alias,task.id)=(NEW.owner_id,NEW.project_alias,NEW.root_task_id);
    IF NOT FOUND THEN
        RAISE EXCEPTION 'Post-merge root task missing in publication scope' USING ERRCODE='23503';
    END IF;
    RETURN NEW;
END;
$trace$;
REVOKE ALL ON FUNCTION forge_agent.post_merge_root_trace() FROM PUBLIC;
CREATE TRIGGER post_merge_root_trace BEFORE INSERT ON forge_agent.post_merge_verifications
    FOR EACH ROW EXECUTE FUNCTION forge_agent.post_merge_root_trace();
