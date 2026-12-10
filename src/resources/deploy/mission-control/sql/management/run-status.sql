\set ON_ERROR_STOP on

BEGIN READ ONLY;

SELECT status, model_id, count(*) AS runs, min(created_at) AS oldest_run
FROM forge_agent.runs
GROUP BY status, model_id
ORDER BY status, model_id;

COMMIT;
