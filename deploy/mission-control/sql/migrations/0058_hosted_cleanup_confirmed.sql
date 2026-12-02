-- M58 fail-closed hosted cleanup_confirmed enforcement in reconciler review_finish.
-- Additive over M56 (applied history stays immutable); preserves legacy projection for verify-feedback.sql.
DO $m58$
DECLARE
 signature text:='forge_coding_reconciler_api.review_finish(uuid,uuid,jsonb)';
 old1 text:=$m58_old1$  IF p_outcome->'verification'->'hosted' IS DISTINCT FROM 'true'::jsonb OR v_candidate IS DISTINCT FROM q.candidate_commit THEN
   RAISE EXCEPTION 'Hosted source mismatch' USING ERRCODE='P0006';END IF;
  receipt:=forge_coding_reconciler_api.record_hosted_checks(q.source_publication_id,q.candidate_commit,coalesce(p_outcome->'verification'->'checks','[]'));$m58_old1$;
 new1 text:=$m58_new1$  IF p_outcome->'verification'->'hosted' IS DISTINCT FROM 'true'::jsonb OR v_candidate IS DISTINCT FROM q.candidate_commit THEN
   RAISE EXCEPTION 'Hosted source mismatch' USING ERRCODE='P0006';END IF;
  IF coalesce(p_outcome->'verification'->>'hosted_status',p_outcome->>'hosted_status')='passed' AND coalesce(p_outcome->'cleanup_confirmed',p_outcome->'verification'->'cleanup_confirmed','false'::jsonb) IS DISTINCT FROM 'true'::jsonb THEN
   RAISE EXCEPTION 'Hosted cleanup not confirmed' USING ERRCODE='P0009';END IF;
  receipt:=forge_coding_reconciler_api.record_hosted_checks(q.source_publication_id,q.candidate_commit,coalesce(p_outcome->'verification'->'checks','[]'));$m58_new1$;
 old2 text:=$m58_old2$   UPDATE forge_agent.coding_reviews SET status='approved',lease_token=NULL,lease_expires_at=NULL,verification=verification||coalesce(p_outcome->'verification','{}'),$m58_old2$;
 new2 text:=$m58_new2$   UPDATE forge_agent.coding_reviews SET status='approved',lease_token=NULL,lease_expires_at=NULL,verification=verification||coalesce(p_outcome->'verification','{}')||jsonb_build_object('cleanup_confirmed','true'::jsonb),$m58_new2$;
 definition text;
BEGIN
 IF (SELECT encode(sha256(convert_to(prosrc,'UTF8')),'hex') FROM pg_proc WHERE oid=signature::regprocedure)<>'fef5b40c0c1e67495754ac9196b9a450c2a40c89f9fa788741df6534eb8946fb' THEN
  RAISE EXCEPTION 'M58 predecessor function drift: %',signature;
 END IF;
 definition:=pg_get_functiondef(signature::regprocedure);
 IF (length(definition)-length(replace(definition,old1,'')))/length(old1)<>1 THEN
  RAISE EXCEPTION 'M58 old1 target not unique: %',signature;
 END IF;
 IF (length(definition)-length(replace(definition,old2,'')))/length(old2)<>1 THEN
  RAISE EXCEPTION 'M58 old2 target not unique: %',signature;
 END IF;
 EXECUTE replace(replace(definition,old1,new1),old2,new2);
END;
$m58$;
DO $m58_legacy$
DECLARE
 signature text:='forge_agent._native_ci_v4_legacy_source(oid,text)';
 old_leg text:=$m58_ol$ IF p_oid='forge_coding_reconciler_api.review_finish(uuid,uuid,jsonb)'::regprocedure THEN
  RETURN replace(p_source,'forge-sdlc-jenkins-v[1-4]:','forge-sdlc-jenkins-v[1-3]:');
 END IF;$m58_ol$;
 new_leg text:=$m58_nl$ IF p_oid='forge_coding_reconciler_api.review_finish(uuid,uuid,jsonb)'::regprocedure THEN
  RETURN replace(replace(replace(p_source,$m58a$  IF coalesce(p_outcome->'verification'->>'hosted_status',p_outcome->>'hosted_status')='passed' AND coalesce(p_outcome->'cleanup_confirmed',p_outcome->'verification'->'cleanup_confirmed','false'::jsonb) IS DISTINCT FROM 'true'::jsonb THEN
   RAISE EXCEPTION 'Hosted cleanup not confirmed' USING ERRCODE='P0009';END IF;
$m58a$,''),$m58b$||jsonb_build_object('cleanup_confirmed','true'::jsonb)$m58b$,''),'forge-sdlc-jenkins-v[1-4]:','forge-sdlc-jenkins-v[1-3]:');
 END IF;$m58_nl$;
 definition text;
BEGIN
 IF (SELECT encode(sha256(convert_to(prosrc,'UTF8')),'hex') FROM pg_proc WHERE oid=signature::regprocedure)<>'0dc4866dba292c6191ede569d80d0a1a5051d33bb2e923257e05c15b5a3c5017' THEN
  RAISE EXCEPTION 'M58 predecessor function drift: %',signature;
 END IF;
 definition:=pg_get_functiondef(signature::regprocedure);
 IF (length(definition)-length(replace(definition,old_leg,'')))/length(old_leg)<>1 THEN
  RAISE EXCEPTION 'M58 legacy target not unique: %',signature;
 END IF;
 EXECUTE replace(definition,old_leg,new_leg);
END;
$m58_legacy$;
