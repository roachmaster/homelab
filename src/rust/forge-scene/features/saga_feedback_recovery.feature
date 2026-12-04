Feature: Feedback delivery can recover an approved stopped repair

  Scenario: The stopped repair can recover its authenticated build feedback
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task is submitted for recovery
    Then the existing repair requeues with the source-bound feedback recovery note

  Scenario: A legacy failure summary is eligible for the same scanner recovery
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the recovery scan runs twice for a legacy failure summary
    Then the existing repair requeues with the source-bound feedback recovery note

  Scenario: The command must use the current task revision
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "a stale task revision"
    Then the recovery is rejected with status "409" and code "revision_conflict" without effects

  Scenario: A malformed idempotency key is refused
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "an invalid key"
    Then the recovery is rejected with status "400" and code "invalid_request" without effects

  Scenario: The escalation must identify the stopped agent
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "a changed workflow reason"
    Then the recovery is rejected with status "409" and code "not_reviewable" without effects

  Scenario: A published result cannot be treated as unavailable feedback
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "a published result on the stopped attempt"
    Then the recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The proof must identify the stopped attempt unit
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "a different stop proof"
    Then the recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The stored stop witness must identify the failed attempt
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "no matching stop witness"
    Then the recovery is rejected with status "409" and code "not_reviewable" without effects

  Scenario: Feedback bytes must match the original digest
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "damaged feedback bytes"
    Then the recovery is rejected with status "409" and code "result_mismatch" without effects

  Scenario: The feedback must match its original source review
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "a changed source review"
    Then the recovery is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Unconfirmed source cleanup blocks recovery
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "unconfirmed source cleanup"
    Then the recovery is rejected with status "409" and code "result_mismatch" without effects

  Scenario: A failed sibling prevents workflow recovery
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "a failed sibling"
    Then the recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Missing reviewer readiness rolls back workflow activation and retry allowance
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "no ready reviewer"
    Then the recovery is rejected with status "503" and code "unavailable" without effects

  Scenario: Recent recovery history applies backoff
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the stopped task requests recovery with "recent recovery history"
    Then the recovery is rejected with status "409" and code "not_reviewable" without effects

  Scenario: Identical replay returns the recorded result
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the previous recovery is replayed with "the same request"
    Then the original recovery receipt is returned without new effects

  Scenario: A different key cannot claim the previously resumed attempt
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the previous recovery is replayed with "a different key"
    Then the recovery is rejected with status "409" and code "idempotency_conflict" without effects

  Scenario: Incomplete saved evidence requires reconciliation
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When the previous recovery is replayed with "missing finish evidence"
    Then the recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Peer recovery depends on a retry event provider
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When peer feedback recovery is attempted with "no retry event provider"
    Then the recovery is rejected with status "503" and code "unavailable" without effects

  Scenario: Peer recovery requires independently bound child evidence
    Given the workflow can recover an approved repair with temporarily unavailable build feedback
    When peer feedback recovery is attempted with "only build feedback evidence"
    Then the recovery is rejected with status "409" and code "result_mismatch" without effects
