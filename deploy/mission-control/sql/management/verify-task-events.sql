-- M21 trace additions are exact; historical catalogs are checked separately.
DO $trace_verify$
DECLARE e record;p record;index_record record;actual jsonb;expected jsonb;
BEGIN
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=21 AND name='coding_event_trace') THEN RAISE EXCEPTION 'Missing task event trace migration21';END IF;
 FOR e IN SELECT * FROM(VALUES
 ('coding_tasks','correlation_id','gen_random_uuid()'::text),
 ('coding_events','event_id','gen_random_uuid()'::text),
 ('coding_events','correlation_id',NULL::text)) AS fields(relation,name,expression) LOOP
 IF NOT EXISTS(SELECT FROM pg_attribute a LEFT JOIN pg_attrdef d ON(d.adrelid,d.adnum)=(a.attrelid,a.attnum)
 WHERE a.attrelid=('forge_agent.'||e.relation)::regclass AND a.attname=e.name AND a.atttypid='uuid'::regtype
 AND a.attnotnull AND NOT a.attisdropped AND a.attidentity='' AND a.attgenerated='' AND a.attcollation=0
 AND pg_get_expr(d.adbin,d.adrelid) IS NOT DISTINCT FROM e.expression) THEN RAISE EXCEPTION 'Trace column drift: %.%',e.relation,e.name;END IF;
 END LOOP;
 FOR e IN SELECT * FROM(VALUES
 ('coding_task_trace_immutable','["forge_agent_owner", true, ["search_path=pg_catalog, pg_temp"]]'),('coding_event_trace_identity','["forge_agent_owner", true, ["search_path=pg_catalog, pg_temp"]]')) AS functions(name,digest) LOOP
 SELECT p0.*,l.lanname INTO p FROM pg_proc p0 JOIN pg_language l ON l.oid=p0.prolang WHERE p0.oid=('forge_agent.'||e.name||'()')::regprocedure;
 IF NOT FOUND OR p.proowner<>'forge_agent_owner'::regrole OR p.lanname<>'plpgsql' OR p.prokind<>'f'
 OR NOT p.prosecdef OR p.proisstrict OR p.proleakproof OR p.proretset OR p.prorettype<>'trigger'::regtype
 OR p.pronargs<>0 OR p.pronargdefaults<>0 OR p.proargnames IS NOT NULL OR p.proallargtypes IS NOT NULL
 OR p.provolatile<>'v' OR p.proparallel<>'u' OR p.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp']
 OR p.proacl IS DISTINCT FROM ARRAY['forge_agent_owner=X/forge_agent_owner']::aclitem[]
 OR jsonb_build_array(pg_get_userbyid(p.proowner),p.prosecdef,p.proconfig)::text<>e.digest THEN RAISE EXCEPTION 'Trace function drift: %',e.name;END IF;
 END LOOP;
 FOR e IN SELECT * FROM(VALUES
 ('coding_tasks','coding_tasks_correlation_id_key','CREATE UNIQUE INDEX coding_tasks_correlation_id_key ON forge_agent.coding_tasks USING btree (correlation_id)',true),
 ('coding_events','coding_events_event_id_key','CREATE UNIQUE INDEX coding_events_event_id_key ON forge_agent.coding_events USING btree (event_id)',true),
 ('coding_events','coding_events_by_correlation_sequence','CREATE INDEX coding_events_by_correlation_sequence ON forge_agent.coding_events USING btree (correlation_id, sequence)',false)) AS indexes(relation,name,definition,is_unique) LOOP
 SELECT x.*,c.relowner INTO index_record FROM pg_index x JOIN pg_class c ON c.oid=x.indexrelid WHERE c.oid=to_regclass('forge_agent.'||e.name);
 IF NOT FOUND OR index_record.indrelid<>('forge_agent.'||e.relation)::regclass OR index_record.relowner<>'forge_agent_owner'::regrole
 OR NOT index_record.indisvalid OR NOT index_record.indisready OR index_record.indisunique IS DISTINCT FROM e.is_unique OR index_record.indisprimary OR index_record.indisexclusion
 OR index_record.indimmediate IS DISTINCT FROM true OR pg_get_indexdef(index_record.indexrelid)<>e.definition THEN RAISE EXCEPTION 'Trace index drift: %',e.name;END IF;
 END LOOP;
 FOR e IN SELECT * FROM(VALUES
 ('coding_tasks','coding_tasks_correlation_id_key','UNIQUE (correlation_id)'),
 ('coding_events','coding_events_event_id_key','UNIQUE (event_id)')) AS constraints(relation,name,definition) LOOP
 IF NOT EXISTS(SELECT FROM pg_constraint c WHERE c.conrelid=('forge_agent.'||e.relation)::regclass AND c.conname=e.name
 AND c.contype='u' AND c.convalidated AND NOT c.condeferrable AND NOT c.condeferred AND pg_get_constraintdef(c.oid)=e.definition) THEN RAISE EXCEPTION 'Trace constraint drift: %',e.name;END IF;
 END LOOP;
 FOR e IN SELECT * FROM(VALUES
 ('coding_tasks','coding_tasks_trace_immutable','CREATE TRIGGER coding_tasks_trace_immutable BEFORE UPDATE ON forge_agent.coding_tasks FOR EACH ROW EXECUTE FUNCTION forge_agent.coding_task_trace_immutable()'),
 ('coding_events','coding_events_trace_identity','CREATE TRIGGER coding_events_trace_identity BEFORE INSERT OR UPDATE ON forge_agent.coding_events FOR EACH ROW EXECUTE FUNCTION forge_agent.coding_event_trace_identity()')) AS triggers(relation,name,definition) LOOP
 IF NOT EXISTS(SELECT FROM pg_trigger t WHERE t.tgrelid=('forge_agent.'||e.relation)::regclass AND t.tgname=e.name
 AND NOT t.tgisinternal AND t.tgenabled='O' AND pg_get_triggerdef(t.oid)=e.definition) THEN RAISE EXCEPTION 'Trace trigger drift: %',e.name;END IF;
 END LOOP;
SELECT jsonb_build_object('kind',c.relkind::text,'persistence',c.relpersistence::text,'row_security',c.relrowsecurity,'force_row_security',c.relforcerowsecurity,'partition',c.relispartition,'owner',pg_get_userbyid(c.relowner),'columns',(SELECT jsonb_agg(jsonb_build_array(a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,pg_get_expr(d.adbin,d.adrelid),a.attidentity,a.attgenerated,a.attcollation) ORDER BY a.attnum) FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum WHERE a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped),'constraints',(SELECT coalesce(jsonb_agg(jsonb_build_array(x.conname,x.contype,pg_get_constraintdef(x.oid),x.convalidated,x.condeferrable,x.condeferred) ORDER BY x.conname),'[]') FROM pg_constraint x WHERE x.conrelid=c.oid),'indexes',(SELECT coalesce(jsonb_agg(jsonb_build_array(i.relname,pg_get_indexdef(i.oid),x.indisvalid,x.indisready) ORDER BY i.relname),'[]') FROM pg_index x JOIN pg_class i ON i.oid=x.indexrelid WHERE x.indrelid=c.oid),'acl',to_jsonb(c.relacl),'triggers',(SELECT coalesce(jsonb_agg(jsonb_build_array(t.tgname,pg_get_triggerdef(t.oid),t.tgenabled) ORDER BY t.tgname),'[]') FROM pg_trigger t WHERE t.tgrelid=c.oid AND NOT t.tgisinternal)) INTO actual FROM pg_class c WHERE c.oid='forge_agent.coding_events'::regclass;
 actual:=jsonb_set(actual,'{acl}',coalesce((SELECT jsonb_agg(entry ORDER BY ord) FROM jsonb_array_elements(actual->'acl') WITH ORDINALITY AS acl(entry,ord) WHERE NOT (entry IN (to_jsonb('muse_events=r/forge_agent_owner'::text),to_jsonb('homelab_mcp=r/forge_agent_owner'::text)))),'[]'::jsonb));
-- M36's progress check is intentionally NOT VALID (legacy progress rows
-- predate the actor field and are grandfathered untouched); the catalogue
-- fingerprint below reflects convalidated=false and the ' NOT VALID'
-- suffix on coding_events_progress_check.
 expected := $shape1${"acl": ["forge_agent_owner=arwdDxt/forge_agent_owner", "forge_agent=ar/forge_agent_owner"], "kind": "r", "owner": "forge_agent_owner", "columns": [["owner_id", "text", true, null, "", "", "100"], ["project_alias", "text", true, null, "", "", "100"], ["task_id", "uuid", true, null, "", "", "0"], ["sequence", "bigint", true, null, "", "", "0"], ["event_kind", "text", true, null, "", "", "100"], ["payload", "jsonb", true, "'{}'::jsonb", "", "", "0"], ["created_at", "timestamp with time zone", true, "clock_timestamp()", "", "", "0"], ["progress_attempt_id", "uuid", false, null, "", "", "0"], ["progress_sequence", "integer", false, null, "", "", "0"], ["event_id", "uuid", true, "gen_random_uuid()", "", "", "0"], ["correlation_id", "uuid", true, null, "", "", "0"]], "indexes": [["coding_events_by_correlation_sequence", "CREATE INDEX coding_events_by_correlation_sequence ON forge_agent.coding_events USING btree (correlation_id, sequence)", true, true], ["coding_events_event_id_key", "CREATE UNIQUE INDEX coding_events_event_id_key ON forge_agent.coding_events USING btree (event_id)", true, true], ["coding_events_pkey", "CREATE UNIQUE INDEX coding_events_pkey ON forge_agent.coding_events USING btree (owner_id, project_alias, task_id, sequence)", true, true], ["coding_events_progress_identity", "CREATE UNIQUE INDEX coding_events_progress_identity ON forge_agent.coding_events USING btree (owner_id, project_alias, task_id, progress_attempt_id, progress_sequence) WHERE (progress_attempt_id IS NOT NULL)", true, true]], "triggers": [["coding_events_trace_identity", "CREATE TRIGGER coding_events_trace_identity BEFORE INSERT OR UPDATE ON forge_agent.coding_events FOR EACH ROW EXECUTE FUNCTION forge_agent.coding_event_trace_identity()", "O"]], "partition": false, "constraints": [["coding_events_event_id_key", "u", "UNIQUE (event_id)", true, false, false], ["coding_events_kind_check", "c", "CHECK ((event_kind = ANY (ARRAY['queued'::text, 'started'::text, 'checkpoint'::text, 'cancel_requested'::text, 'cancelled'::text, 'awaiting_review'::text, 'completed'::text, 'failed'::text, 'quota_blocked'::text, 'blocked_auth'::text, 'blocked_permission'::text, 'needs_reconcile'::text, 'resumed'::text])))", true, false, false], ["coding_events_payload_check", "c", "CHECK ((jsonb_typeof(payload) = 'object'::text))", true, false, false], ["coding_events_pkey", "p", "PRIMARY KEY (owner_id, project_alias, task_id, sequence)", true, false, false], ["coding_events_progress_attempt_fk", "f", "FOREIGN KEY (owner_id, project_alias, task_id, progress_attempt_id) REFERENCES forge_agent.coding_attempts(owner_id, project_alias, task_id, attempt_id)", true, false, false], ["coding_events_progress_check", "c", "CHECK (((((progress_attempt_id IS NULL) AND (progress_sequence IS NULL)) OR ((progress_attempt_id IS NOT NULL) AND ((progress_sequence >= 1) AND (progress_sequence <= 128)) AND (event_kind = 'checkpoint'::text) AND ((payload - ARRAY['attempt_id'::text, 'progress_sequence'::text, 'stage'::text, 'summary'::text, 'actor'::text]) = '{}'::jsonb) AND (payload ?& ARRAY['attempt_id'::text, 'progress_sequence'::text, 'stage'::text, 'summary'::text, 'actor'::text]) AND (jsonb_typeof((payload -> 'attempt_id'::text)) = 'string'::text) AND ((payload ->> 'attempt_id'::text) = (progress_attempt_id)::text) AND (jsonb_typeof((payload -> 'progress_sequence'::text)) = 'number'::text) AND ((payload ->> 'progress_sequence'::text) = (progress_sequence)::text) AND (jsonb_typeof((payload -> 'stage'::text)) = 'string'::text) AND (((progress_sequence = 1) AND ((payload ->> 'stage'::text) = 'plan'::text)) OR ((progress_sequence > 1) AND ((payload ->> 'stage'::text) = 'progress'::text))) AND (jsonb_typeof((payload -> 'summary'::text)) = 'string'::text) AND ((octet_length((payload ->> 'summary'::text)) >= 1) AND (octet_length((payload ->> 'summary'::text)) <= 4096)) AND (btrim((payload ->> 'summary'::text), ' \t\r\n'::text) <> ''::text) AND ((payload ->> 'summary'::text) !~ '[\u0001-\b\u000b-\u001f-]'::text) AND (jsonb_typeof((payload -> 'actor'::text)) = 'object'::text) AND ((payload -> 'actor'::text) ?& ARRAY['kind'::text, 'id'::text]) AND (((payload -> 'actor'::text) ->> 'kind'::text) = 'worker'::text) AND ((octet_length(btrim(((payload -> 'actor'::text) ->> 'id'::text))) >= 1) AND (octet_length(btrim(((payload -> 'actor'::text) ->> 'id'::text))) <= 128)))) IS TRUE)) NOT VALID", false, false, false], ["coding_events_sequence_check", "c", "CHECK (((sequence >= 1) AND (sequence <= '9007199254740991'::bigint)))", true, false, false], ["coding_events_sequence_kind_check", "c", "CHECK (((((sequence = 1) AND (event_kind = 'queued'::text)) OR ((sequence > 1) AND (event_kind <> 'queued'::text))) IS TRUE))", true, false, false], ["coding_events_task_fk", "f", "FOREIGN KEY (owner_id, project_alias, task_id) REFERENCES forge_agent.coding_tasks(owner_id, project_alias, id)", true, false, false]], "persistence": "p", "row_security": false, "force_row_security": false}$shape1$::jsonb;
 IF EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=54 AND name='pg_proxy_preparation') THEN
  expected := jsonb_set(expected,'{acl}','["forge_agent_owner=arwdDxt/forge_agent_owner", "forge_agent=ar/forge_agent_owner", "forge_coding_reconciler=r/forge_agent_owner", "forge_coding_worker=r/forge_agent_owner", "muse_proxy_writer=r/forge_agent_owner"]'::jsonb);
 END IF;
 IF EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=55 AND name='pg_proxy_cutover') THEN
  expected := jsonb_set(expected,'{acl}',(SELECT jsonb_agg(CASE WHEN entry::text='"forge_agent=ar/forge_agent_owner"' THEN '"forge_agent=r/forge_agent_owner"'::jsonb ELSE entry END ORDER BY ord) FROM jsonb_array_elements(expected->'acl') WITH ORDINALITY AS a(entry,ord)));
 END IF;
 IF EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=61 AND name='jetstream_outbox') THEN
  expected := jsonb_set(expected,'{triggers}',jsonb_build_array(jsonb_build_array(
   'capture_jetstream_task_event',
   $trigger$CREATE TRIGGER capture_jetstream_task_event AFTER INSERT ON forge_agent.coding_events FOR EACH ROW WHEN ((new.event_kind = ANY (ARRAY['queued'::text, 'resumed'::text]))) EXECUTE FUNCTION forge_agent.capture_jetstream_task_event()$trigger$,
   'O')) || (expected->'triggers'));
 END IF;
 IF actual IS DISTINCT FROM expected THEN RAISE EXCEPTION 'Task event catalogue drift';END IF;
 SELECT p0.*,l.lanname INTO p FROM pg_proc p0 JOIN pg_language l ON l.oid=p0.prolang WHERE p0.oid='forge_external_agent_api.event_binding(text,text,uuid)'::regprocedure;
 IF NOT FOUND OR p.proowner<>'forge_agent_owner'::regrole OR p.lanname<>'plpgsql' OR p.prokind<>'f' OR NOT p.prosecdef OR p.proisstrict OR p.proleakproof OR p.proretset
 OR p.prorettype<>'jsonb'::regtype OR p.pronargs<>3 OR p.pronargdefaults<>0 OR p.proallargtypes IS NOT NULL
 OR p.proargnames IS DISTINCT FROM ARRAY['p_owner','p_project','p_task'] OR p.provolatile<>'v' OR p.proparallel<>'u'
 OR p.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp'] OR p.proacl IS DISTINCT FROM ARRAY['forge_agent_owner=X/forge_agent_owner','forge_agent=X/forge_agent_owner']::aclitem[]
 OR jsonb_build_array(pg_get_userbyid(p.proowner),p.prosecdef,p.proconfig)::text<>'["forge_agent_owner", true, ["search_path=pg_catalog, pg_temp"]]' THEN RAISE EXCEPTION 'External event binding function drift';END IF;
END;
$trace_verify$;
