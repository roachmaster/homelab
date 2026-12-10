-- Drop the 11 retired stale tables and the three foreign keys from surviving
-- tables that referenced them. Every DROP uses IF EXISTS so this migration
-- applies cleanly both on a fresh database built from 0001..0081 and on a
-- live database where the operator already dropped the tables by hand.

ALTER TABLE forge_agent.runs
    DROP CONSTRAINT IF EXISTS runs_mail_thread_owner_fk;

ALTER TABLE forge_agent.messages
    DROP CONSTRAINT IF EXISTS messages_run_id_tool_call_id_fkey,
    DROP CONSTRAINT IF EXISTS messages_run_id_tool_result_call_id_fkey;

DROP TABLE IF EXISTS forge_agent.jenkins_stage_log_chunks;
DROP TABLE IF EXISTS forge_agent.jenkins_stage_results;
DROP TABLE IF EXISTS forge_agent.jenkins_event_deliveries;
DROP TABLE IF EXISTS forge_agent.jenkins_observations;
DROP TABLE IF EXISTS forge_agent.jenkins_events;
DROP TABLE IF EXISTS forge_agent.mail_messages;
DROP TABLE IF EXISTS forge_agent.mail_threads;
DROP TABLE IF EXISTS forge_agent.tool_results;
DROP TABLE IF EXISTS forge_agent.tool_calls;
DROP TABLE IF EXISTS forge_agent.gpu_worker_readiness;
DROP TABLE IF EXISTS forge_agent.inference_results;
