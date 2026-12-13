-- Align native v4 system-node argv at phases 17 and 39 with the Rust verifier.
-- Preserve the M59 function signature, attributes and grants.
DO $m93$
DECLARE
 signature text:='forge_agent._native_ci_v4_main_receipt_valid(jsonb,jsonb,text)';
 old_arg text:=$m93_old$"PACKAGE=forge-system","FEATURES=node"$m93_old$;
 new_arg text:=$m93_new$"PACKAGE=forge-clients","FEATURES=node"$m93_new$;
 definition text;
BEGIN
 IF (SELECT encode(sha256(convert_to(prosrc,'UTF8')),'hex') FROM pg_proc WHERE oid=signature::regprocedure) IS DISTINCT FROM '06366a4d6c08a93b73116b5ef4f8156e062ef59ccdcd5270eea82820c6dc7384' THEN
  RAISE EXCEPTION 'M93 predecessor function drift: %',signature;
 END IF;
 definition:=pg_get_functiondef(signature::regprocedure);
 IF (length(definition)-length(replace(definition,old_arg,'')))/length(old_arg)<>4 THEN
  RAISE EXCEPTION 'M93 system-node target count drift: %',signature;
 END IF;
 EXECUTE replace(definition,old_arg,new_arg);
END;
$m93$;
