-- Preserve every accepted event, including out-of-order observations. A proxy
-- reconnects from workspace_main_target independently of broker availability.
LOCK TABLE forge_agent.post_merge_verifications IN SHARE ROW EXCLUSIVE MODE;
CREATE TABLE forge_agent.workspace_merge_wakeups (
    event_id uuid PRIMARY KEY REFERENCES forge_agent.post_merge_verifications(post_merge_id),
    owner_id text NOT NULL,
    project_alias text NOT NULL,
    revision text NOT NULL CHECK (revision ~ '^[0-9a-f]{40}$'),
    predecessor text,
    observed_at timestamptz NOT NULL,
    published_at timestamptz,
    stream_sequence bigint,
    CHECK ((published_at IS NULL) = (stream_sequence IS NULL)),
    CHECK (stream_sequence > 0)
);
CREATE INDEX workspace_merge_successors ON forge_agent.workspace_merge_wakeups(owner_id,project_alias,predecessor);
CREATE INDEX workspace_merge_pending ON forge_agent.workspace_merge_wakeups(owner_id,observed_at,event_id)
    WHERE published_at IS NULL;
REVOKE ALL ON forge_agent.workspace_merge_wakeups FROM PUBLIC;

-- Existing receipts participate in ancestry discovery, including the first
-- start after upgrading a database which already has confirmed merges.
INSERT INTO forge_agent.workspace_merge_wakeups(event_id,owner_id,project_alias,revision,predecessor,observed_at)
SELECT v.post_merge_id,v.owner_id,v.project_alias,v.merge_commit,
       coalesce(v.merge_receipt #>> '{receipt,expected_main}', a.intent->>'expected_main'),v.created_at
  FROM forge_agent.post_merge_verifications v
  LEFT JOIN forge_agent.coding_workflow_actions a ON v.source_kind='native' AND a.action_id=v.source_action_id;

-- Prefer the last observed terminal tip for historical disjoint histories.
-- A workspace still has to fetch and verify the remote revision before use.
WITH tips AS (
    SELECT DISTINCT ON (w.owner_id,w.project_alias) w.*
      FROM forge_agent.workspace_merge_wakeups w
     WHERE NOT EXISTS (SELECT FROM forge_agent.workspace_merge_wakeups later
                        WHERE (later.owner_id,later.project_alias,later.predecessor)=(w.owner_id,w.project_alias,w.revision))
     ORDER BY w.owner_id,w.project_alias,w.observed_at DESC,w.event_id DESC
)
INSERT INTO forge_agent.workspace_main_target AS target(owner_id,project_alias,post_merge_id,sequence,revision)
SELECT tips.owner_id,tips.project_alias,tips.event_id,
       1+coalesce((SELECT max((state->'desired'->>'sequence')::bigint) FROM forge_agent.workspace_sync
                    WHERE (owner_id,project_alias)=(tips.owner_id,tips.project_alias)),0),tips.revision
  FROM tips
ON CONFLICT (owner_id,project_alias) DO UPDATE
SET post_merge_id=EXCLUDED.post_merge_id,revision=EXCLUDED.revision,sequence=greatest(target.sequence+1,EXCLUDED.sequence)
WHERE target.revision<>EXCLUDED.revision;

CREATE OR REPLACE FUNCTION forge_agent.capture_workspace_main_target()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE
    current_revision text;
    tip text;
    tip_id uuid;
    predecessor text := NEW.merge_receipt #>> '{receipt,expected_main}';
BEGIN
    IF predecessor IS NULL AND NEW.source_kind='native' THEN
        SELECT a.intent->>'expected_main' INTO predecessor FROM forge_agent.coding_workflow_actions a
         WHERE a.action_id=NEW.source_action_id;
    END IF;
    INSERT INTO forge_agent.workspace_merge_wakeups(event_id,owner_id,project_alias,revision,predecessor,observed_at)
    VALUES(NEW.post_merge_id,NEW.owner_id,NEW.project_alias,NEW.merge_commit,predecessor,NEW.created_at);
    INSERT INTO forge_agent.workspace_main_target(owner_id,project_alias,post_merge_id,sequence,revision)
    SELECT NEW.owner_id,NEW.project_alias,NEW.post_merge_id,
           coalesce(max((state->'desired'->>'sequence')::bigint),0)+1,NEW.merge_commit
      FROM forge_agent.workspace_sync WHERE (owner_id,project_alias)=(NEW.owner_id,NEW.project_alias)
    ON CONFLICT (owner_id,project_alias) DO NOTHING;
    SELECT revision INTO STRICT current_revision FROM forge_agent.workspace_main_target
     WHERE (owner_id,project_alias)=(NEW.owner_id,NEW.project_alias) FOR UPDATE;
    -- Traverse only known successors. Missing predecessors can arrive later.
    -- UNION deduplicates historical observations and bounds cyclic input.
    WITH RECURSIVE chain(revision) AS (
        SELECT current_revision
        UNION
        SELECT w.revision FROM chain JOIN forge_agent.workspace_merge_wakeups w ON
            (w.owner_id,w.project_alias,w.predecessor)=(NEW.owner_id,NEW.project_alias,chain.revision)
    )
    SELECT CASE WHEN count(*)=1 THEN min(chain.revision) END INTO tip FROM chain
     WHERE NOT EXISTS (SELECT FROM forge_agent.workspace_merge_wakeups w WHERE
            (w.owner_id,w.project_alias,w.predecessor)=(NEW.owner_id,NEW.project_alias,chain.revision));
    IF tip IS NOT NULL AND tip <> current_revision THEN
        SELECT event_id INTO STRICT tip_id FROM forge_agent.workspace_merge_wakeups
         WHERE (owner_id,project_alias,revision)=(NEW.owner_id,NEW.project_alias,tip)
         ORDER BY observed_at,event_id LIMIT 1;
        UPDATE forge_agent.workspace_main_target SET revision=tip,post_merge_id=tip_id,sequence=sequence+1
         WHERE (owner_id,project_alias)=(NEW.owner_id,NEW.project_alias);
    END IF;
    RETURN NEW;
END;
$fn$;
