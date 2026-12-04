-- Preserve prior receipts and the logical event. At most one replacement
-- provider action is admitted after exact cleanup of unusable CI evidence.
CREATE TABLE forge_agent.main_verification_retries(
 event_id uuid PRIMARY KEY,
 attempt_id uuid NOT NULL UNIQUE CHECK(attempt_id<>event_id),
 owner_id text NOT NULL,
 project_alias text NOT NULL,
 worker_role name NOT NULL,
 generation integer NOT NULL,
 lease_token uuid NOT NULL,
 request jsonb NOT NULL,
 observation jsonb NOT NULL,
 cleanup jsonb NOT NULL,
 created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
REVOKE ALL ON forge_agent.main_verification_retries FROM PUBLIC;

CREATE FUNCTION forge_coding_reconciler_api.main_verification_claim(p_worker text,p_delivery boolean)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE job jsonb;attempt uuid;
BEGIN
 IF p_delivery IS TRUE THEN
  job:=forge_coding_reconciler_api.delivery_claim(p_worker);
 ELSE
  job:=forge_coding_reconciler_api.post_merge_claim(p_worker);
 END IF;
 IF job IS NULL THEN RETURN NULL;END IF;
 SELECT r.attempt_id INTO attempt FROM forge_agent.main_verification_retries r
 WHERE r.event_id=(job->>'post_merge_id')::uuid AND r.owner_id=job->>'owner_id' AND r.project_alias=job->>'project_alias' AND r.worker_role=session_user;
 IF attempt IS NULL AND EXISTS(SELECT FROM forge_agent.main_verification_retries WHERE event_id=(job->>'post_merge_id')::uuid) THEN
  RAISE EXCEPTION 'Main verification attempt scope denied' USING ERRCODE='42501';END IF;
 RETURN job||jsonb_build_object('verification_attempt_id',attempt,'retry_unusable_evidence',true);
END;$fn$;

CREATE FUNCTION forge_coding_reconciler_api.main_verification_retry(p_id uuid,p_generation integer,p_token uuid,p_cleanup jsonb)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE owner_scope text:=current_setting('forge.coding_owner',true);r forge_agent.main_verification_retries%ROWTYPE;
 a forge_agent.post_merge_verifications%ROWTYPE;o forge_agent.delivery_operations%ROWTYPE;d forge_agent.delivery_ledger%ROWTYPE;
 project text;candidate text;frozen jsonb;previous jsonb;native_row boolean;
BEGIN
 IF jsonb_typeof(p_cleanup) IS DISTINCT FROM 'object' OR octet_length(p_cleanup::text)>65536 THEN
  RAISE EXCEPTION 'Invalid main verification cleanup' USING ERRCODE='22023';END IF;
 SELECT * INTO r FROM forge_agent.main_verification_retries WHERE event_id=p_id;
 IF FOUND THEN
  IF r.owner_id IS DISTINCT FROM owner_scope OR r.worker_role<>session_user THEN
   RAISE EXCEPTION 'Main verification attempt scope denied' USING ERRCODE='42501';END IF;
  IF r.generation=p_generation AND r.lease_token=p_token THEN
   IF r.cleanup IS DISTINCT FROM p_cleanup THEN
    RAISE EXCEPTION 'Main verification retry replay conflict' USING ERRCODE='P0009';END IF;
   RETURN true;
  END IF;
  RETURN false;
 END IF;
 native_row:=EXISTS(SELECT FROM forge_agent.post_merge_verifications WHERE post_merge_id=p_id);
 IF native_row THEN
  a:=forge_agent.post_merge_lock(p_id);
  IF NOT forge_coding_reconciler_api.post_merge_start_allowed(p_id,p_generation,p_token) THEN RETURN false;END IF;
  project:=a.project_alias;candidate:=a.merge_commit;frozen:=a.request;previous:=a.receipt;
 ELSE
  o:=forge_agent.delivery_operation_lock(p_id);
  IF o.kind<>'verify' OR NOT forge_coding_reconciler_api.delivery_start_allowed(p_id,p_generation,p_token) THEN RETURN false;END IF;
  SELECT * INTO STRICT d FROM forge_agent.delivery_ledger WHERE verification_id=o.verification_id;
  project:=o.project_alias;candidate:=d.commit_sha;frozen:=o.request;previous:=o.receipt;
 END IF;
 IF frozen IS NULL OR previous->'retry_after_cleanup' IS DISTINCT FROM 'true'::jsonb
 OR NOT forge_agent.delivery_own_cleanup(p_id,frozen,p_cleanup,candidate) THEN
  RAISE EXCEPTION 'Main verification retry cleanup is unproven' USING ERRCODE='P0009';END IF;
 INSERT INTO forge_agent.main_verification_retries(event_id,attempt_id,owner_id,project_alias,worker_role,generation,lease_token,request,observation,cleanup)
 VALUES(p_id,gen_random_uuid(),owner_scope,project,session_user,p_generation,p_token,frozen,previous,p_cleanup);
 IF native_row THEN
  UPDATE forge_agent.post_merge_verifications SET status='pending',request=NULL,receipt=NULL,lease_token=NULL,lease_role=NULL,lease_until=NULL,
   next_poll_at=clock_timestamp(),updated_at=clock_timestamp() WHERE post_merge_id=p_id;
 ELSE
  UPDATE forge_agent.delivery_operations SET status='queued',request=NULL,receipt=NULL,lease_token=NULL,lease_role=NULL,lease_until=NULL,
   next_poll_at=clock_timestamp(),updated_at=clock_timestamp() WHERE operation_id=p_id;
 END IF;
 PERFORM pg_notify('forge_coding_jobs','');
 RETURN true;
END;$fn$;

CREATE FUNCTION forge_coding_reconciler_api.main_verification_checkpoint(p_id uuid,p_generation integer,p_token uuid,p_request jsonb)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE r forge_agent.main_verification_retries%ROWTYPE;a forge_agent.post_merge_verifications%ROWTYPE;
 o forge_agent.delivery_operations%ROWTYPE;d forge_agent.delivery_ledger%ROWTYPE;
BEGIN
 SELECT * INTO STRICT r FROM forge_agent.main_verification_retries WHERE event_id=p_id
 AND owner_id=current_setting('forge.coding_owner',true) AND worker_role=session_user;
 IF p_request->>'verification_profile' IS DISTINCT FROM r.request->>'verification_profile'
 OR p_request->>'gate_manifest_sha256' IS DISTINCT FROM r.request->>'gate_manifest_sha256' THEN
  RAISE EXCEPTION 'Main verification retry policy changed' USING ERRCODE='22023';END IF;
 IF EXISTS(SELECT FROM forge_agent.post_merge_verifications WHERE post_merge_id=p_id) THEN
  a:=forge_agent.post_merge_lock(p_id);
  IF NOT forge_coding_reconciler_api.post_merge_start_allowed(p_id,p_generation,p_token) THEN
   RAISE EXCEPTION 'Main verification start denied' USING ERRCODE='P0008';END IF;
  IF NOT forge_agent.delivery_request_valid(p_request,r.attempt_id,a.workflow_id,a.project_alias,a.merge_commit,a.merge_tree,a.correlation_id) THEN
   RAISE EXCEPTION 'Invalid main verification attempt request' USING ERRCODE='22023';END IF;
  IF a.request IS NOT NULL AND a.request IS DISTINCT FROM p_request THEN
   RAISE EXCEPTION 'Main verification attempt request conflict' USING ERRCODE='P0009';END IF;
  UPDATE forge_agent.post_merge_verifications SET request=p_request,updated_at=clock_timestamp() WHERE post_merge_id=p_id;
 ELSE
  o:=forge_agent.delivery_operation_lock(p_id);
  IF o.kind<>'verify' OR NOT forge_coding_reconciler_api.delivery_start_allowed(p_id,p_generation,p_token) THEN
   RAISE EXCEPTION 'Main verification start denied' USING ERRCODE='P0008';END IF;
  SELECT * INTO STRICT d FROM forge_agent.delivery_ledger WHERE verification_id=o.verification_id;
  IF NOT forge_agent.delivery_request_valid(p_request,r.attempt_id,d.transport_scope_id,d.project_alias,d.commit_sha,d.tree_sha,d.correlation_id) THEN
   RAISE EXCEPTION 'Invalid main verification attempt request' USING ERRCODE='22023';END IF;
  IF o.request IS NOT NULL AND o.request IS DISTINCT FROM p_request THEN
   RAISE EXCEPTION 'Main verification attempt request conflict' USING ERRCODE='P0009';END IF;
  UPDATE forge_agent.delivery_operations SET request=p_request,updated_at=clock_timestamp() WHERE operation_id=p_id;
 END IF;
 RETURN true;
END;$fn$;

-- The existing completion contract validates successful receipts against the
-- checkpoint. Only terminal cancellation proof is hard-bound to the original
-- event ID there, so handle that proof against the replacement attempt here.
CREATE FUNCTION forge_coding_reconciler_api.main_verification_finish(p_id uuid,p_generation integer,p_token uuid,p_status text,p_receipt jsonb,p_summary text)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$
DECLARE r forge_agent.main_verification_retries%ROWTYPE;a forge_agent.post_merge_verifications%ROWTYPE;
 o forge_agent.delivery_operations%ROWTYPE;d forge_agent.delivery_ledger%ROWTYPE;
 value jsonb:=jsonb_build_object('status',p_status,'receipt',p_receipt,'summary',p_summary);
 native_row boolean;
BEGIN
 SELECT * INTO STRICT r FROM forge_agent.main_verification_retries WHERE event_id=p_id
 AND owner_id=current_setting('forge.coding_owner',true) AND worker_role=session_user;
 native_row:=EXISTS(SELECT FROM forge_agent.post_merge_verifications WHERE post_merge_id=p_id);
 IF p_status IS NULL OR p_status NOT IN('failed','superseded') THEN
  IF native_row THEN RETURN forge_coding_reconciler_api.post_merge_finish(p_id,p_generation,p_token,p_status,p_receipt,p_summary);END IF;
  RETURN forge_coding_reconciler_api.delivery_finish(p_id,p_generation,p_token,p_status,p_receipt,p_summary);
 END IF;
 IF p_summary IS NULL OR octet_length(p_summary)>4096 OR jsonb_typeof(p_receipt) IS DISTINCT FROM 'object' OR octet_length(p_receipt::text)>262144 THEN
  RAISE EXCEPTION 'Invalid verification finish' USING ERRCODE='22023';END IF;
 IF native_row THEN
  a:=forge_agent.post_merge_lock(p_id);
  IF a.finish_token=p_token AND a.finish_generation=p_generation AND a.finish_role=session_user THEN
   IF a.finish_value IS DISTINCT FROM value THEN RAISE EXCEPTION 'Post merge outcome conflict' USING ERRCODE='P0009';END IF;
   RETURN true;
  END IF;
  IF a.request IS NULL THEN RETURN forge_coding_reconciler_api.post_merge_finish(p_id,p_generation,p_token,p_status,p_receipt,p_summary);END IF;
  IF forge_coding_reconciler_api.post_merge_renew(p_id,p_generation,p_token) IS DISTINCT FROM true THEN
   RAISE EXCEPTION 'Main verification lease lost' USING ERRCODE='P0008';END IF;
  IF a.request->>'action_id' IS DISTINCT FROM r.attempt_id::text OR NOT forge_agent.delivery_own_cleanup(r.attempt_id,a.request,p_receipt,a.merge_commit) THEN
   RAISE EXCEPTION 'Main verification attempt cleanup is unproven' USING ERRCODE='P0009';END IF;
  UPDATE forge_agent.post_merge_verifications SET status=p_status,receipt=p_receipt,summary=p_summary,lease_token=NULL,lease_role=NULL,lease_until=NULL,
   finish_token=p_token,finish_generation=p_generation,finish_role=session_user,finish_value=value,updated_at=clock_timestamp() WHERE post_merge_id=p_id;
  IF p_status='failed' THEN
   INSERT INTO forge_agent.post_merge_remediations(post_merge_id,owner_id,project_alias,workflow_id,root_task_id,merge_commit,summary,receipt)
   VALUES(a.post_merge_id,a.owner_id,a.project_alias,a.workflow_id,a.root_task_id,a.merge_commit,p_summary,p_receipt);
  END IF;
  PERFORM pg_notify('forge_coding_jobs','');
 ELSE
  o:=forge_agent.delivery_operation_lock(p_id);
  IF forge_agent.delivery_operation_replayed(p_id,p_generation,p_token,value) THEN RETURN true;END IF;
  IF o.request IS NULL THEN RETURN forge_coding_reconciler_api.delivery_finish(p_id,p_generation,p_token,p_status,p_receipt,p_summary);END IF;
  SELECT * INTO STRICT d FROM forge_agent.delivery_ledger WHERE verification_id=o.verification_id;
  IF o.kind<>'verify' OR o.request->>'action_id' IS DISTINCT FROM r.attempt_id::text
  OR NOT forge_agent.delivery_own_cleanup(r.attempt_id,o.request,p_receipt,d.commit_sha) THEN
   RAISE EXCEPTION 'Main verification attempt cleanup is unproven' USING ERRCODE='P0009';END IF;
  PERFORM forge_agent.delivery_operation_finish(p_id,p_generation,p_token,p_status,p_receipt,p_summary);
  UPDATE forge_agent.delivery_ledger SET verification_status=p_status,verification_receipt=p_receipt,verification_summary=p_summary,updated_at=clock_timestamp()
   WHERE verification_id=d.verification_id;
  PERFORM forge_agent.delivery_enqueue_successors(d.verification_id);
 END IF;
 RETURN true;
END;$fn$;

REVOKE ALL ON FUNCTION forge_coding_reconciler_api.main_verification_claim(text,boolean),
 forge_coding_reconciler_api.main_verification_retry(uuid,integer,uuid,jsonb),
 forge_coding_reconciler_api.main_verification_checkpoint(uuid,integer,uuid,jsonb),
 forge_coding_reconciler_api.main_verification_finish(uuid,integer,uuid,text,jsonb,text) FROM PUBLIC;
