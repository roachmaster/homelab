Feature: An approved implementation resumes with its original Plan and evidence

  Scenario: A preserved no-source review supports a single implementation retry
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator authorizes the implementation retry
    Then the same implementation queues with its approved Plan and one new recovery charge

  Scenario: A verified shutdown can recover the same approved implementation
    Given an approved implementation can recover from stale Plan direction after a shutdown receipt
    When the operator authorizes the implementation retry
    Then the same implementation queues with its approved Plan and one new recovery charge

  Scenario: Identical replay returns the saved recovery charge
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the same implementation retry is repeated with "the original key"
    Then the saved implementation receipt returns without another charge

  Scenario: A new key cannot charge the same attempt again
    Given an approved implementation can recover from stale Plan direction after a shutdown receipt
    When the same implementation retry is repeated with "a changed key"
    Then the implementation retry is rejected with status "409" and code "idempotency_conflict" without effects

  Scenario: Recovery requires the preceding startup continuation receipt
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "no startup recovery receipt"
    Then the implementation retry is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Recovery requires an approved historical Plan
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "no approved historical Plan"
    Then the implementation retry is rejected with status "409" and code "plan_changed" without effects

  Scenario: The published Plan digest must match the saved decision
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "a changed historical Plan digest"
    Then the implementation retry is rejected with status "409" and code "plan_changed" without effects

  Scenario: A missing independent decision blocks implementation
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "no independent approval"
    Then the implementation retry is rejected with status "409" and code "plan_changed" without effects

  Scenario: An invalid independent verdict cannot authorize implementation
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "an invalid independent verdict"
    Then the implementation retry is rejected with status "409" and code "plan_changed" without effects

  Scenario: The stopped Plan must have a workspace receipt
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "no approved Plan workspace receipt"
    Then the implementation retry is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The no-source implementation must retain the Plan workspace
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "a different stopped implementation workspace"
    Then the implementation retry is rejected with status "409" and code "review_changed" without effects

  Scenario: The local review must confirm cleanup
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "unconfirmed local cleanup"
    Then the implementation retry is rejected with status "409" and code "review_changed" without effects

  Scenario: The no-source review must bind the published implementation result
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "a changed no-source result"
    Then the implementation retry is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Only the documented shutdown outcome can resume
    Given an approved implementation can recover from stale Plan direction after a shutdown receipt
    When the operator requests the retry with "an incorrect shutdown summary"
    Then the implementation retry is rejected with status "409" and code "not_plan_direction_defect" without effects

  Scenario: The shutdown receipt must use the current source revision
    Given an approved implementation can recover from stale Plan direction after a shutdown receipt
    When the operator requests the retry with "a stale shutdown receipt"
    Then the implementation retry is rejected with status "409" and code "source_changed" without effects

  Scenario: A shutdown with result chunks requires reconciliation
    Given an approved implementation can recover from stale Plan direction after a shutdown receipt
    When the operator requests the retry with "historical result chunks"
    Then the implementation retry is rejected with status "409" and code "source_changed" without effects

  Scenario: An existing publication requires reconciliation
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "a retained publication"
    Then the implementation retry is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Unresolved retry evidence prevents an additional admission
    Given an approved implementation can recover from stale Plan direction after a shutdown receipt
    When the operator requests the retry with "unresolved feedback evidence"
    Then the implementation retry is rejected with status "409" and code "retry_exhausted" without effects

  Scenario: Readiness rollback removes the provisional recovery charge
    Given an approved implementation can recover from stale Plan direction after a no-source review
    When the operator requests the retry with "no ready reviewer"
    Then the implementation retry is rejected with status "503" and code "unavailable" without effects
