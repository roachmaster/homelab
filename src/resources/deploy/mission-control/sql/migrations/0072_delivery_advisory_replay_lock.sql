-- Lock an unresolved diagnostic before comparing or attaching a recovered message ID.
-- Two lost-ACK replays cannot both win with different source events.
DO $migration$
DECLARE route regprocedure:='forge_event_relay_api.record_max_delivery(text,text,bigint,bigint,uuid)'::regprocedure;
        definition text;
BEGIN
    IF (SELECT encode(sha256(convert_to(prosrc,'UTF8')),'hex') FROM pg_proc WHERE oid=route)<>'c9fe56d3ab1e7038f615674a8195fa2d9214fd97284329689d5b06dd19b87509' THEN
        RAISE EXCEPTION 'Unexpected M71 delivery diagnostic implementation';
    END IF;
    definition:=pg_get_functiondef(route);
    EXECUTE replace(definition,'SELECT * INTO STRICT prior FROM forge_agent.task_delivery_alerts WHERE advisory_id=p_advisory;','SELECT * INTO STRICT prior FROM forge_agent.task_delivery_alerts WHERE advisory_id=p_advisory FOR UPDATE;');
    IF (SELECT encode(sha256(convert_to(prosrc,'UTF8')),'hex') FROM pg_proc WHERE oid=route)<>'1f504c3dd60f8ae56dd259091a76b31cfb80da5f852da889e2deee96f6fdb0ba' THEN
        RAISE EXCEPTION 'Delivery diagnostic replay lock was not installed';
    END IF;
END; $migration$;
