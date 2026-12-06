-- M59 additive alignment for native CI v4 script-tests phase (Rust forge-repo-tools).
-- Additive over M56 (applied migration 0056 stays immutable; v2/v3 receipts keep their original checks).
DO $m59$
DECLARE
 signature text:='forge_agent._native_ci_v4_main_receipt_valid(jsonb,jsonb,text)';
 old_cmd text:=$m59_old$["/usr/bin/python3","-B","-m","unittest","discover","-s","src/rust/scripts/tests","-v"]$m59_old$;
 new_cmd text:=$m59_new$["/usr/bin/make","test","PACKAGE=forge-repo-tools","FEATURES=","ALL_FEATURES=0","NO_DEFAULT_FEATURES=0"]$m59_new$;
 definition text;
BEGIN
 IF (SELECT encode(sha256(convert_to(prosrc,'UTF8')),'hex') FROM pg_proc WHERE oid=signature::regprocedure)<>'5e40ead06147309b464a61c6747afe7878e6e586c35a3cd8b0732e78c25a50b2' THEN
  RAISE EXCEPTION 'M59 predecessor function drift: %',signature;
 END IF;
 definition:=pg_get_functiondef(signature::regprocedure);
 IF (length(definition)-length(replace(definition,old_cmd,'')))/length(old_cmd)<>2 THEN
  RAISE EXCEPTION 'M59 script-tests target count drift: %',signature;
 END IF;
 EXECUTE replace(definition,old_cmd,new_cmd);
END;
$m59$;
