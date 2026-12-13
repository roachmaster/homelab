-- M93 pins the native CI v4 system-node package correction.
DO $m93_verify$
DECLARE item record;actual text;
BEGIN
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=93) THEN RETURN;END IF;
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=93 AND name='native_ci_v4_system_node_package') THEN
  RAISE EXCEPTION 'M93 native v4 system-node package migration identity drift';
 END IF;
 FOR item IN SELECT * FROM(VALUES
 ('forge_agent._native_ci_v4_main_receipt_valid(jsonb,jsonb,text)','18f6c5a8f1191f9400a81f1cb35c9d3134dad5feabae0541da33ef109484f0ca','boolean',false,'i','sql'))expected(signature,source_sha256,result_type,security_definer,volatility,language) LOOP
  SELECT encode(sha256(convert_to(p.prosrc,'UTF8')),'hex') INTO actual FROM pg_proc p
  WHERE p.oid=to_regprocedure(item.signature) AND p.proowner='forge_agent_owner'::regrole
  AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp'] AND p.prokind='f'
  AND p.prorettype=to_regtype(item.result_type) AND p.prosecdef=item.security_definer
  AND p.provolatile=item.volatility::"char" AND p.prolang=(SELECT oid FROM pg_language WHERE lanname=item.language);
  IF (SELECT ARRAY(SELECT unnest(p.proacl::text[]) ORDER BY 1) FROM pg_proc p WHERE p.oid=to_regprocedure(item.signature)) IS DISTINCT FROM ARRAY['forge_agent_owner=X/forge_agent_owner'] THEN
   RAISE EXCEPTION 'M93 helper ACL drift: %',item.signature;
  END IF;
  IF actual IS DISTINCT FROM item.source_sha256 THEN
   RAISE EXCEPTION 'M59 source/security drift at M93: %',item.signature;
  END IF;
 END LOOP;
END;
$m93_verify$;
