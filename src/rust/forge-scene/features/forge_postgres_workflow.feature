Feature: PostgreSQL workflow operations preserve scoped evidence and transaction outcomes
  The public workflow providers retain the original task evidence when a recovery is
  replayed, refused, or interrupted. Each scenario declares the expected database
  operations for its evidence and verifies their order and bound inputs.

  Scenario: A matching owner continuation replays the same queued receipt
    Given the workflow database can find the locked task and its completed owner continuation for key "owner-resume"
    When the owner repeats continuation with key "owner-resume" twice
    Then both responses retain revision "8" and a queued receipt
    And only the project lock, task lookup, and owner action lookup commit twice

  Scenario: An incomplete owner continuation receipt requires reconciliation
    Given the workflow database can find the locked task and its incomplete owner continuation for key "owner-resume"
    When the owner requests continuation with key "owner-resume"
    Then the request is rejected with "reconcile_required"
    And only the project lock, task lookup, and owner action lookup roll back

  Scenario: An orphaned owner follow-up blocks another continuation
    Given the workflow database can find a follow-up without an original continuation for key "owner-resume"
    When the owner requests continuation with key "owner-resume"
    Then the request is rejected with "reconcile_required"
    And the action replay lookup and orphan check finish without queueing work

  Scenario: A mismatched owner history blocks another continuation
    Given the workflow database can find an owner continuation outside its saved source history for key "owner-resume"
    When the owner requests continuation with key "owner-resume"
    Then the request is rejected with "reconcile_required"
    And the bounded owner history lookup rolls back before the control receipt lookup

  Scenario: An occupied control receipt blocks a different continuation
    Given the workflow database can find the key "owner-resume" on an existing control receipt
    When the owner requests continuation with key "owner-resume"
    Then the request is rejected with "idempotency_conflict"
    And the owner scoped control receipt lookup rolls back without writing a replacement

  Scenario: Plan recovery requires the original continuation action
    Given the workflow database can find the stopped plan but no completed continuation action
    When the operator tries to resume the stopped plan
    Then the request is rejected with "source_changed"
    And the locked workflow and continuation action lookups roll back before reading attempts

  Scenario: Plan recovery requires materialization evidence for the reconciled attempt
    Given the workflow database can find the stopped plan and stop receipt without a materialization attestation
    When the operator tries to resume the stopped plan
    Then the request is rejected with "materialization_not_attested"
    And the attempt, stop receipt, and materialization lookups roll back before retry admission

  Scenario: A benign retry allowance race releases the savepoint
    Given the retry database can return benign allowance SQL state "P0009"
    When the coordinator applies the retry allowance to the root task
    Then the coordinator completes without a store error
    And the amendment rolls back to its savepoint and the transaction commits

  Scenario: A fatal retry allowance failure releases the savepoint and aborts
    Given the retry database can return fatal allowance SQL state "XX000"
    When the coordinator applies the retry allowance to the root task
    Then the coordinator returns store error "database error [XX000]: allowance update failed"
    And the amendment rolls back to its savepoint and the transaction aborts

  Scenario: The coordinator locks the root under its owner scope
    Given the workflow database can return a UUID for the matching owner and root task
    When the coordinator requests the root task lock
    Then the owner-scoped lookup completes and the database commits without writing
