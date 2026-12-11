-- Exact installed claim bodies, including their common predicate. The original
-- M16 and M22 verifiers independently check their full prior bodies and grants.
DO $verify$
DECLARE p record; installed pg_proc%ROWTYPE;
BEGIN
    IF NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=68) THEN RETURN; END IF;
    FOR p IN SELECT * FROM (VALUES
        ('forge_coding_reconciler_api.merge_claim(text)','e5282de43667a495ae8a7aaaf865e049e604e99b8518477b72d7cbc54e4a698f'),
        ('forge_external_workflow_delivery_api.claim(text,text)','362c2ba28e77fe6f92e43d7a956181c7f1f5fb09d91abfb57f88d5010db0d0e4'),
        ('forge_coding_reconciler_api.observe_release_target(text,text,text,text,text)','3e4b94dfd2d0284c26d5ae14942b36825c4a904ad450254c9ae58b2499d07b23'),
        ('forge_coding_reconciler_api.record_release_candidate(text,text,uuid,text,text,text)','c29ae4e8b78e1a98cf3ede30024407840469c3c41a671dd46e87261eb114cff5'),
        ('forge_agent.main_merge_admissible(text,text,text,uuid,uuid)','e6c0d677400080444d8263b0c88bf3bee84922d1ae7885212f7badc2df87c80b')
    ) AS signatures(signature,digest) LOOP
        SELECT * INTO STRICT installed FROM pg_proc WHERE oid=p.signature::regprocedure;
        IF installed.proowner<>'forge_agent_owner'::regrole
           OR (encode(sha256(convert_to(installed.prosrc,'UTF8')),'hex')<>CASE
               WHEN p.signature='forge_agent.main_merge_admissible(text,text,text,uuid,uuid)' AND EXISTS
                    (SELECT FROM forge_agent.schema_migrations WHERE version=69) THEN '2922d74698baca84a40cbf83ae8ee0b4e8e8a1373979efce3cc11d1cd9b9bf75' ELSE p.digest END)
           OR installed.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp'] THEN
            RAISE EXCEPTION 'Main merge admission authority drift for %',p.signature;
        END IF;
        IF p.signature IN ('forge_coding_reconciler_api.observe_release_target(text,text,text,text,text)',
                           'forge_coding_reconciler_api.record_release_candidate(text,text,uuid,text,text,text)') AND
            (NOT installed.prosecdef OR installed.provolatile<>'v'
             OR NOT has_function_privilege('forge_coding_reconciler',installed.oid,'EXECUTE')
             OR EXISTS (SELECT FROM aclexplode(coalesce(installed.proacl,acldefault('f',installed.proowner))) a
                         WHERE a.grantee NOT IN(installed.proowner,'forge_coding_reconciler'::regrole)
                            OR (a.grantee<>installed.proowner AND a.is_grantable))) THEN
            RAISE EXCEPTION 'Release observer scope drift for %',p.signature;
        END IF;
    END LOOP;
    IF EXISTS (SELECT FROM pg_class c
                 WHERE c.oid='forge_agent.main_release_candidates'::regclass
                   AND (c.relowner<>'forge_agent_owner'::regrole OR EXISTS
                       (SELECT FROM aclexplode(coalesce(c.relacl,acldefault('r',c.relowner))) a
                         WHERE a.grantee<>c.relowner))) THEN
        RAISE EXCEPTION 'Release candidate storage privilege drift';
    END IF;
    SELECT * INTO STRICT installed FROM pg_proc WHERE oid='forge_agent.main_merge_admissible(text,text,text,uuid,uuid)'::regprocedure;
    IF installed.prosecdef OR installed.provolatile<>'v' OR EXISTS
        (SELECT FROM aclexplode(coalesce(installed.proacl,acldefault('f',installed.proowner))) a
          WHERE a.grantee<>installed.proowner) THEN
        RAISE EXCEPTION 'Main merge admission helper authority drift';
    END IF;
END;
$verify$;
\ir verify-fenced-merge-recovery.sql
