-- The standalone M59 verification entry point follows the installed successor.
SELECT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=93) AS native_ci_v4_m93
\gset
\if :native_ci_v4_m93
\ir verify-native-ci-v4-system-node-package.sql
\else
-- M59 pins the aligned native CI v4 main receipt validator; M56/M58 predecessor verifiers stay valid.
DO $m59_verify$
DECLARE item record;actual text;
BEGIN
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=59) THEN RETURN;END IF;
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=59 AND name='native_ci_v4_script_tests') THEN
  RAISE EXCEPTION 'M59 native v4 script-tests migration identity drift';
 END IF;
 FOR item IN SELECT * FROM(VALUES
 ('forge_agent._native_ci_v4_main_receipt_valid(jsonb,jsonb,text)','06366a4d6c08a93b73116b5ef4f8156e062ef59ccdcd5270eea82820c6dc7384','boolean',false,'i','sql'))expected(signature,source_sha256,result_type,security_definer,volatility,language) LOOP
  SELECT encode(sha256(convert_to(p.prosrc,'UTF8')),'hex') INTO actual FROM pg_proc p
  WHERE p.oid=to_regprocedure(item.signature) AND p.proowner='forge_agent_owner'::regrole
  AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp'] AND p.prokind='f'
  AND p.prorettype=to_regtype(item.result_type) AND p.prosecdef=item.security_definer
  AND p.provolatile=item.volatility::"char" AND p.prolang=(SELECT oid FROM pg_language WHERE lanname=item.language);
  IF (SELECT ARRAY(SELECT unnest(p.proacl::text[]) ORDER BY 1) FROM pg_proc p WHERE p.oid=to_regprocedure(item.signature)) IS DISTINCT FROM ARRAY['forge_agent_owner=X/forge_agent_owner'] THEN
   RAISE EXCEPTION 'M59 helper ACL drift: %',item.signature;
  END IF;
  IF actual IS DISTINCT FROM item.source_sha256 THEN
   RAISE EXCEPTION 'M59 source/security drift: %',item.signature;
  END IF;
 END LOOP;
END;
$m59_verify$;
\endif
