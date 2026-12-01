-- M58 pins updated hosted cleanup_confirmed enforcement; M56/M15 predecessor verifiers stay valid.
DO $m58_verify$
DECLARE item record;actual text;
BEGIN
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=58) THEN RETURN;END IF;
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=58 AND name='hosted_cleanup_confirmed') THEN
  RAISE EXCEPTION 'M58 hosted cleanup migration identity drift';
 END IF;
 FOR item IN SELECT * FROM(VALUES
 ('forge_agent._native_ci_v4_legacy_source(oid,text)','7e2639390aa982e7140adb8c3e621147f0da8e1e4b5bcf7effb66b48cfe893c7','text',false,'s','plpgsql'),
 ('forge_coding_reconciler_api.review_finish(uuid,uuid,jsonb)','4dc5bd0f373a1dddd98debcdc660929d6a0f7107f8c0cf2f77efc0396287b9b8','jsonb',true,'v','plpgsql'))expected(signature,source_sha256,result_type,security_definer,volatility,language) LOOP
  SELECT encode(sha256(convert_to(p.prosrc,'UTF8')),'hex') INTO actual FROM pg_proc p
  WHERE p.oid=to_regprocedure(item.signature) AND p.proowner='forge_agent_owner'::regrole
  AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp'] AND p.prokind='f'
  AND p.prorettype=to_regtype(item.result_type) AND p.prosecdef=item.security_definer
  AND p.provolatile=item.volatility::"char" AND p.prolang=(SELECT oid FROM pg_language WHERE lanname=item.language);
  IF item.signature='forge_agent._native_ci_v4_legacy_source(oid,text)' AND (SELECT ARRAY(SELECT unnest(p.proacl::text[]) ORDER BY 1) FROM pg_proc p WHERE p.oid=to_regprocedure(item.signature)) IS DISTINCT FROM ARRAY['forge_agent_owner=X/forge_agent_owner'] THEN
   RAISE EXCEPTION 'M58 helper ACL drift: %',item.signature;
  END IF;
  IF item.signature='forge_coding_reconciler_api.review_finish(uuid,uuid,jsonb)' AND (SELECT ARRAY(SELECT unnest(p.proacl::text[]) ORDER BY 1) FROM pg_proc p WHERE p.oid=to_regprocedure(item.signature)) IS DISTINCT FROM ARRAY['forge_agent_owner=X/forge_agent_owner','forge_coding_reconciler=X/forge_agent_owner'] THEN
   RAISE EXCEPTION 'M58 review_finish ACL drift: %',item.signature;
  END IF;
  IF actual IS DISTINCT FROM item.source_sha256 THEN
   RAISE EXCEPTION 'M58 source/security drift: %',item.signature;
  END IF;
 END LOOP;
END;
$m58_verify$;
