Feature: External review recovery retains immutable artifacts and consumed allowance

  Scenario: A failed Plan review can reacquire trusted source
    Given the operator can recover an external Plan with unavailable context
    When the operator submits the authorized infrastructure recovery
    Then the original source returns to its workflow with the spent allowance retained

  Scenario: A transport exception preserves the twenty spent review admissions
    Given the operator can recover external Plan transport after the retry limit
    When the operator submits the authorized infrastructure recovery
    Then the original source returns to its workflow with the spent allowance retained

  Scenario: A code context exception retains the approved Plan and the prepared candidate
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator submits the authorized infrastructure recovery
    Then the original source returns to its workflow with the spent allowance retained

  Scenario: Exact replay returns the saved receipt under a fresh grant
    Given the operator can recover external Plan transport after the retry limit
    When the recorded recovery is submitted again with "the original fields"
    Then the original receipt returns without repeating the evidence lock

  Scenario: A different reason conflicts with the existing recovery request
    Given the operator can recover an external Plan with unavailable context
    When the recorded recovery is submitted again with "a different reason"
    Then the infrastructure recovery is rejected with status "409" and code "idempotency_conflict" without effects

  Scenario: A different key cannot admit a second infrastructure recovery
    Given the operator can recover an external code review with its historical Plan and candidate
    When the recorded recovery is submitted again with "a different key"
    Then the infrastructure recovery is rejected with status "409" and code "recovery_exhausted" without effects

  Scenario: The operator path requires a configured grant provider
    Given the operator can recover an external Plan with unavailable context
    When the operator requests recovery with "no configured grant provider"
    Then the infrastructure recovery is rejected with status "403" and code "denied" without effects

  Scenario: The grant must authorize the exact reviewer and workflow
    Given the operator can recover external Plan transport after the retry limit
    When the operator requests recovery with "a denied grant"
    Then the infrastructure recovery is rejected with status "403" and code "denied" without effects

  Scenario: The author role must remain active
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator requests recovery with "a disabled author scope"
    Then the infrastructure recovery is rejected with status "403" and code "denied" without effects

  Scenario: The request must bind the current root revision
    Given the operator can recover an external Plan with unavailable context
    When the operator requests recovery with "a stale revision"
    Then the infrastructure recovery is rejected with status "409" and code "revision_conflict" without effects

  Scenario: A held workflow lease blocks recovery
    Given the operator can recover external Plan transport after the retry limit
    When the operator requests recovery with "a held workflow lease"
    Then the infrastructure recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The failed reviewer requires a durable reconciliation receipt
    Given the operator can recover an external Plan with unavailable context
    When the operator requests recovery with "no failed native reviewer receipt"
    Then the infrastructure recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The code review stop proof must match its native unit
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator requests recovery with "a changed stop unit"
    Then the infrastructure recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The transport exception requires a matching exhausted event
    Given the operator can recover external Plan transport after the retry limit
    When the operator requests recovery with "a missing exhaustion event"
    Then the infrastructure recovery is rejected with status "409" and code "not_reviewable" without effects

  Scenario: A different target cannot supply exhausted code-review evidence
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator requests recovery with "an exhaustion event for a different target"
    Then the infrastructure recovery is rejected with status "409" and code "not_reviewable" without effects

  Scenario: Explicit root cancellation blocks a transport recovery
    Given the operator can recover external Plan transport after the retry limit
    When the operator requests recovery with "an explicit cancellation"
    Then the infrastructure recovery is rejected with status "409" and code "not_reviewable" without effects

  Scenario: Another active workflow action blocks code recovery
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator requests recovery with "another workflow action"
    Then the infrastructure recovery is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The published author artifact must match its immutable target
    Given the operator can recover an external Plan with unavailable context
    When the operator requests recovery with "changed author artifact bytes"
    Then the infrastructure recovery is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Code recovery requires the original independent Plan approval
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator requests recovery with "a changed approved-Plan verdict"
    Then the infrastructure recovery is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Code recovery requires the original completed preparation receipt
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator requests recovery with "a stale prepared candidate"
    Then the infrastructure recovery is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Retry event support is mandatory for post-fix transport rescue
    Given the operator can recover external Plan transport after the retry limit
    When the operator requests recovery with "no retry event support"
    Then the infrastructure recovery is rejected with status "409" and code "not_reviewable" without effects

  Scenario: A failed save rolls back reopened tasks and the review
    Given the operator can recover an external code review with its historical Plan and candidate
    When the operator requests recovery with "a failure to record the restored workflow"
    Then the workflow write failure rolls back the source and review changes
