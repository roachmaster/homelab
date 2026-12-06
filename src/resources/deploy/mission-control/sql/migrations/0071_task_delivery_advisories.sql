-- Broker exhaustion is a transport incident. Preserve both the coding event
-- and its task retry allowance. The scoped relay can only submit observations.
CREATE TABLE forge_agent.task_delivery_alerts (
    advisory_id text PRIMARY KEY,
    observer_owner text NOT NULL,
    owner_id text,
    observed_event uuid,
    pool text NOT NULL,
    stream_sequence bigint NOT NULL CHECK (stream_sequence>0),
    deliveries bigint NOT NULL CHECK (deliveries>0),
    event_id uuid REFERENCES forge_agent.coding_events(event_id),
    CHECK ((event_id IS NULL) = (owner_id IS NULL)),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX task_delivery_alerts_by_owner ON forge_agent.task_delivery_alerts(owner_id,created_at);
REVOKE ALL ON forge_agent.task_delivery_alerts FROM PUBLIC;
DO $readers$ BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname='muse_events') THEN
        REVOKE ALL ON forge_agent.task_delivery_alerts FROM muse_events;
    END IF;
END; $readers$;

CREATE FUNCTION forge_event_relay_api.record_max_delivery(
    p_advisory text,p_pool text,p_seq bigint,p_count bigint,p_event uuid
) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE scope_owner text:=current_setting('forge.coding_owner',true);
        matched_event uuid; matched_owner text; prior forge_agent.task_delivery_alerts%ROWTYPE;
BEGIN
    IF scope_owner IS NULL OR NOT EXISTS (SELECT FROM forge_agent.jetstream_relay_owners WHERE owner_id=scope_owner) THEN
        RAISE EXCEPTION 'Relay scope denied' USING ERRCODE='42501';
    END IF;
    IF p_advisory IS NULL OR p_advisory!~'^[A-Za-z0-9-]{1,64}$'
       OR p_pool IS NULL OR p_pool!~'^[a-z0-9-]{1,63}$' OR p_seq IS NULL OR p_seq<1 OR p_count IS NULL OR p_count<1 THEN
        RAISE EXCEPTION 'Invalid max-delivery advisory' USING ERRCODE='22023';
    END IF;
    -- A broker sequence on its own can be reused after a stream rebuild. An
    -- original message ID on its own only identifies an attempted publication.
    -- Bind both to an acknowledged publication in the current relay scope.
    PERFORM 1 FROM forge_agent.jetstream_outbox o
     WHERE (o.owner_id,o.coding_event_id,o.profile)=(scope_owner,p_event,p_pool) FOR SHARE;
    SELECT e.event_id,e.owner_id INTO matched_event,matched_owner FROM forge_agent.coding_events e
     WHERE e.event_id=p_event AND e.owner_id=scope_owner AND
       (EXISTS(SELECT FROM forge_agent.jetstream_outbox o
                 WHERE (o.owner_id,o.coding_event_id,o.profile,o.stream_sequence)=(e.owner_id,e.event_id,p_pool,p_seq))
        OR EXISTS(SELECT FROM forge_agent.retired_dispatch r WHERE (r.event_id,r.profile,r.stream_sequence)=(e.event_id,p_pool,p_seq)));
    INSERT INTO forge_agent.task_delivery_alerts(advisory_id,observer_owner,owner_id,pool,stream_sequence,deliveries,event_id,observed_event)
      VALUES(p_advisory,scope_owner,matched_owner,p_pool,p_seq,p_count,matched_event,p_event)
      ON CONFLICT(advisory_id) DO NOTHING;
    IF FOUND THEN
        PERFORM pg_notify('forge_task_delivery_alerts','');
    ELSE
        SELECT * INTO STRICT prior FROM forge_agent.task_delivery_alerts WHERE advisory_id=p_advisory;
        IF prior.observer_owner IS DISTINCT FROM scope_owner OR
           (prior.pool,prior.stream_sequence,prior.deliveries) IS DISTINCT FROM (p_pool,p_seq,p_count)
           OR (p_event IS NOT NULL AND prior.observed_event IS NOT NULL AND prior.observed_event<>p_event)
           OR (prior.event_id IS NOT NULL AND matched_event IS NOT NULL AND prior.event_id<>matched_event) THEN
            RAISE EXCEPTION 'Conflicting max-delivery advisory replay' USING ERRCODE='P0009';
        END IF;
        IF prior.event_id IS NULL AND p_event IS NOT NULL THEN
            UPDATE forge_agent.task_delivery_alerts SET owner_id=matched_owner,event_id=matched_event,observed_event=p_event
             WHERE advisory_id=p_advisory AND event_id IS NULL;
        END IF;
    END IF;
    RETURN true;
END; $fn$;
REVOKE ALL ON FUNCTION forge_event_relay_api.record_max_delivery(text,text,bigint,bigint,uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_event_relay_api.record_max_delivery(text,text,bigint,bigint,uuid) TO forge_event_relay;

-- Readiness must verify the migration and enrolled owner independently of
-- traffic. Broker ACK permission alone does not qualify an incident consumer.
CREATE FUNCTION forge_event_relay_api.delivery_alerts_ready()
RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
    SELECT session_user='forge_event_relay' AND EXISTS
        (SELECT FROM forge_agent.jetstream_relay_owners WHERE owner_id=current_setting('forge.coding_owner',true))
       AND has_function_privilege(session_user,'forge_event_relay_api.record_max_delivery(text,text,bigint,bigint,uuid)','EXECUTE')
$fn$;
REVOKE ALL ON FUNCTION forge_event_relay_api.delivery_alerts_ready() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION forge_event_relay_api.delivery_alerts_ready() TO forge_event_relay;

-- Existing protected delivery observers may inspect the incidents associated
-- with their project. Only the database administrator can inspect unassigned
-- broker evidence. Neither view nor reader can alter the task retry allowance.
CREATE VIEW forge_coding_reconciler_api.task_delivery_alerts WITH (security_barrier=true) AS
SELECT a.advisory_id,a.created_at,e.project_alias,e.task_id,e.event_id,a.pool,a.stream_sequence,a.deliveries
  FROM forge_agent.task_delivery_alerts a JOIN forge_agent.coding_events e
    ON (e.event_id,e.owner_id)=(a.event_id,a.owner_id)
 WHERE a.owner_id=current_setting('forge.coding_owner',true)
   AND EXISTS (SELECT FROM forge_agent.delivery_capability_grants g
                WHERE (g.worker_role,g.owner_id,g.project_alias,g.capability)=(session_user,a.owner_id,e.project_alias,'observe') AND g.enabled);
REVOKE ALL ON forge_coding_reconciler_api.task_delivery_alerts FROM PUBLIC;
GRANT SELECT ON forge_coding_reconciler_api.task_delivery_alerts TO forge_coding_reconciler;

-- A broker ACK can be lost after the server accepted publication. The alert
-- may arrive first. The later receipt links it without broker redelivery.
CREATE FUNCTION forge_agent.link_confirmed_delivery_alert() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
BEGIN
    UPDATE forge_agent.task_delivery_alerts a SET owner_id=NEW.owner_id,event_id=NEW.coding_event_id
     WHERE a.event_id IS NULL AND a.observer_owner=NEW.owner_id AND a.observed_event=NEW.coding_event_id
       AND a.pool=NEW.profile AND a.stream_sequence=NEW.stream_sequence;
    RETURN NEW;
END; $fn$;
REVOKE ALL ON FUNCTION forge_agent.link_confirmed_delivery_alert() FROM PUBLIC;
CREATE INDEX task_delivery_alerts_unassigned ON forge_agent.task_delivery_alerts(observed_event,pool,stream_sequence)
    WHERE event_id IS NULL;
CREATE TRIGGER link_confirmed_delivery_alert AFTER UPDATE OF stream_sequence ON forge_agent.jetstream_outbox
    FOR EACH ROW WHEN (NEW.coding_event_id IS NOT NULL AND OLD.stream_sequence IS NULL AND NEW.stream_sequence IS NOT NULL)
    EXECUTE FUNCTION forge_agent.link_confirmed_delivery_alert();
