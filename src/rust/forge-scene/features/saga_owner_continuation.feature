Feature: Owner continuation preserves reviewed source and spent allowance

  Scenario: The owner authorizes one continuation using the stopped workspace
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the owner authorizes the continuation
    Then the same task is queued at the next revision with retained source feedback
    And the owner action and control receipt preserve the spent allowance

  Scenario: Identical replay returns the original result
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the same owner request is sent twice
    Then the stored receipt is returned without duplicate writes or notifications

  Scenario: Missing finish evidence requires reconciliation
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the completed action has lost its finish receipt before replay
    Then the owner request is rejected with status "409" and code "reconcile_required" with no committed effects

  Scenario: The owner's request must use the current revision
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "a stale revision"
    Then the owner request is rejected with status "409" and code "not_reviewable" with no committed effects

  Scenario: The workflow must be escalated
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "a non-escalated workflow"
    Then the owner request is rejected with status "409" and code "not_reviewable" with no committed effects

  Scenario: The source review must identify the current author attempt
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "a mismatched author attempt"
    Then the owner request is rejected with status "409" and code "result_mismatch" with no committed effects

  Scenario: The critic attempt must prove the same reviewed target
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "a mismatched critic target"
    Then the owner request is rejected with status "409" and code "result_mismatch" with no committed effects

  Scenario: The approved plan must match the source artifact
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "an invalid approved plan digest"
    Then the owner request is rejected with status "409" and code "result_mismatch" with no committed effects

  Scenario: The storage adapter must prove the owner capability
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "a missing owner capability"
    Then the owner request is rejected with status "503" and code "unavailable" with no committed effects

  Scenario: A readiness failure rolls back the attempted workflow activation
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "no matching readiness"
    Then the owner request is rejected with status "503" and code "unavailable" with no committed effects

  Scenario: A capacity failure rolls back the attempted workflow activation
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "a full project queue"
    Then the owner request is rejected with status "503" and code "queue_full" with no committed effects

  Scenario: A follow-up without its original owner action requires reconciliation
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "an orphaned follow-up"
    Then the owner request is rejected with status "409" and code "reconcile_required" with no committed effects

  Scenario: Reusing a follow-up idempotency key for a different request conflicts
    Given the owner can authorize a source-bound continuation after the repair budget is spent
    When the source fixture has "a conflicting follow-up replay"
    Then the owner request is rejected with status "409" and code "idempotency_conflict" with no committed effects
