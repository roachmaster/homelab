\set ON_ERROR_STOP on

BEGIN;

DO $test$
DECLARE
    conversation uuid := gen_random_uuid();
    other_conversation uuid := gen_random_uuid();
    run uuid := gen_random_uuid();
BEGIN
    INSERT INTO forge_agent.conversations (id, owner_id)
    VALUES (conversation, 'fixture-owner'), (other_conversation, 'fixture-owner');

    INSERT INTO forge_agent.runs (id, conversation_id, request_id, model_id)
    VALUES (run, conversation, 'request-example', 'gpt-oss-20b');

    BEGIN
        INSERT INTO forge_agent.runs (id, conversation_id, request_id, model_id)
        VALUES (gen_random_uuid(), conversation, 'request-example', 'gpt-oss-20b');
        RAISE EXCEPTION 'Accepted a duplicate request ID for the conversation';
    EXCEPTION WHEN unique_violation THEN
        NULL;
    END;

    INSERT INTO forge_agent.messages (conversation_id, position, run_id, role, content)
    VALUES (conversation, 1, run, 'user', 'Count the lines in README.md.');

    BEGIN
        INSERT INTO forge_agent.messages (conversation_id, position, run_id, role, content)
        VALUES (other_conversation, 1, run, 'user', 'Wrong conversation');
        RAISE EXCEPTION 'Accepted a message for a different conversation';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL;
    END;

    INSERT INTO forge_agent.messages (conversation_id, position, run_id, role, content)
    VALUES (conversation, 2, run, 'assistant', 'README.md has 12 lines.');

    INSERT INTO forge_agent.run_events (run_id, sequence, event_type)
    VALUES (run, 1, 'queued'), (run, 2, 'completed');

    IF (SELECT count(*) FROM forge_agent.messages WHERE conversation_id = conversation) <> 2 THEN
        RAISE EXCEPTION 'Expected two transcript entries';
    END IF;
END;
$test$;

ROLLBACK;
