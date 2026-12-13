-- M95 pins the disambiguated external_observation_checkpoint function body and ACLs.
DO $m95_verify$
DECLARE item record; actual text;
BEGIN
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=95) THEN RETURN; END IF;
 IF NOT EXISTS(SELECT FROM forge_agent.schema_migrations WHERE version=95 AND name='external_observation_checkpoint_disambiguation') THEN
  RAISE EXCEPTION 'M95 external_observation_checkpoint disambiguation migration identity drift';
 END IF;
 FOR item IN SELECT * FROM(VALUES
 ('forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb)','f9fbbef0710eb696f9ec1bb0c6329489b9f18f2b9e8cc737248ba5ce4e4990e7','jsonb',true,'v','plpgsql'))expected(signature,source_sha256,result_type,security_definer,volatility,language) LOOP
  SELECT encode(sha256(convert_to(p.prosrc,'UTF8')),'hex') INTO actual FROM pg_proc p
  WHERE p.oid=to_regprocedure(item.signature) AND p.proowner='forge_agent_owner'::regrole
  AND p.proconfig=ARRAY['search_path=pg_catalog, pg_temp'] AND p.prokind='f'
  AND p.prorettype=to_regtype(item.result_type) AND p.prosecdef=item.security_definer
  AND p.provolatile=item.volatility::"char" AND p.prolang=(SELECT oid FROM pg_language WHERE lanname=item.language);
  IF (SELECT ARRAY(SELECT unnest(p.proacl::text[]) ORDER BY 1) FROM pg_proc p WHERE p.oid=to_regprocedure(item.signature))
     IS DISTINCT FROM ARRAY['forge_agent_owner=X/forge_agent_owner','forge_coding_reconciler=X/forge_agent_owner'] THEN
   RAISE EXCEPTION 'M95 external_observation_checkpoint ACL drift: %',item.signature;
  END IF;
  IF actual IS DISTINCT FROM item.source_sha256 THEN
   RAISE EXCEPTION 'M70 source/security drift at M95: %',item.signature;
  END IF;
 END LOOP;
END;
$m95_verify$;
