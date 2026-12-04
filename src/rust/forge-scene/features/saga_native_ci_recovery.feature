Feature: Stopped native CI recovery preserves source and review history

  Scenario: Stopped CI registration reprepares without approving the source
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification of the stopped source
    Then one new review retains the stopped source and requests verification

  Scenario: A deployed helper fix allows one manual exception with the budget spent
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification of the stopped source
    Then one new review retains the stopped source and requests verification

  Scenario: Reprepare exact replay returns the stored receipt
    Given the operator can reprepare a stopped native CI context
    When a completed request is sent again with "the same fields"
    Then the saved review receipt returns without collecting proof again

  Scenario: Reprepare replay with a different note conflicts
    Given the operator can reprepare a stopped native CI context
    When a completed request is sent again with "a different note"
    Then verification is rejected with status "409" and code "idempotency_conflict" without effects

  Scenario: Reprepare replay requires the durable finish evidence
    Given the operator can reprepare a stopped native CI context
    When a completed request is sent again with "missing review evidence"
    Then verification is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Post-fix exact replay returns the stored receipt
    Given the operator can verify a stopped source after the helper fix
    When a completed request is sent again with "the same fields"
    Then the saved review receipt returns without collecting proof again

  Scenario: Post-fix replay with a different note conflicts
    Given the operator can verify a stopped source after the helper fix
    When a completed request is sent again with "a different note"
    Then verification is rejected with status "409" and code "idempotency_conflict" without effects

  Scenario: Post-fix replay requires the durable finish evidence
    Given the operator can verify a stopped source after the helper fix
    When a completed request is sent again with "missing review evidence"
    Then verification is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Stale source revisions cannot reprepare a new review
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "a stale revision"
    Then verification is rejected with status "409" and code "not_reviewable" without effects

  Scenario: A started process cannot be safely registered again
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "a process that already started"
    Then verification is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Reprepare depends on durable retry event support
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "no retry event support"
    Then verification is rejected with status "503" and code "unavailable" without effects

  Scenario: Reprepare refuses an invalid stopped process identity
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "a changed stop unit"
    Then verification is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Reprepare checks the approved plan belongs to the source
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "an unrelated plan"
    Then verification is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Reprepare blocks when an action is pending for the workflow
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "a pending workflow action"
    Then verification is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Reprepare rolls back the retry event when the reviewer is unavailable
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "no reviewer readiness"
    Then verification is rejected with status "503" and code "unavailable" without effects

  Scenario: Reprepare cannot consume a spent retry event
    Given the operator can reprepare a stopped native CI context
    When the operator requests verification with "a spent automatic allowance"
    Then verification is rejected with status "409" and code "retry_exhausted" without effects

  Scenario: Post-fix recovery requires the same completed review receipt
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "a mismatched finish receipt"
    Then verification is rejected with status "409" and code "not_reviewable" without effects

  Scenario: Post-fix recovery requires that all original checks were skipped
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "a checked stage"
    Then verification is rejected with status "409" and code "not_reviewable" without effects

  Scenario: Post-fix recovery refuses a changed approved plan artifact
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "a mismatched plan artifact"
    Then verification is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Post-fix recovery blocks when a sibling attempt is still active
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "a live sibling attempt"
    Then verification is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Post-fix recovery preserves an operator cancellation
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "an operator cancellation"
    Then verification is rejected with status "409" and code "not_reviewable" without effects

  Scenario: Post-fix proof must match the locked infrastructure digest
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "a different proof digest"
    Then verification is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Post-fix recovery requires the exhausted event
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "an unspent infrastructure event"
    Then verification is rejected with status "409" and code "retry_exhausted" without effects

  Scenario: Post-fix recovery releases its ledger lock after readiness rollback
    Given the operator can verify a stopped source after the helper fix
    When the operator requests verification with "no reviewer readiness"
    Then verification is rejected with status "503" and code "unavailable" without effects
