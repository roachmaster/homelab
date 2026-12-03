Feature: Policy incident continuation binds historical evidence and requires a new Plan

  Scenario: Inspection returns the stable retained source fingerprint
    Given the operator can continue a stopped workflow after its role grant changed
    When the retained workflow is inspected twice
    Then inspection identifies the retained tasks without writing state

  Scenario: Fresh planning uses the recorded delivery head
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "the recorded main head"
    Then a new Plan queues with the original history and allowance intact

  Scenario: Fresh planning uses the root base when no delivery head is recorded
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "no recorded main head"
    Then a new Plan queues with the original history and allowance intact

  Scenario: Changing the historical task revision invalidates inspection
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "new source history"
    Then continuation is rejected with status "409" and code "source_changed" without effects

  Scenario: Changing private retry evidence invalidates inspection
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "new retry evidence"
    Then continuation is rejected with status "409" and code "source_changed" without effects

  Scenario: An unrelated escalation cannot admit this continuation
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "an unrelated escalation"
    Then continuation is rejected with status "409" and code "not_policy_incident" without effects

  Scenario: Readiness failure rolls back provisional workflow reactivation
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "no ready reviewer"
    Then continuation is rejected with status "503" and code "unavailable" without effects

  Scenario: Project capacity failure leaves the prior workflow stopped
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "a full project queue"
    Then continuation is rejected with status "503" and code "queue_full" without effects

  Scenario: The author must hold their configured feature branch
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "an unowned branch"
    Then continuation is rejected with status "409" and code "branch_not_qualified" without effects

  Scenario: An operator cancellation receipt prevents continuation
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "an operator cancellation receipt"
    Then continuation is rejected with status "409" and code "operator_cancelled" without effects

  Scenario: An operator cancellation request in the event history prevents continuation
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "an operator cancellation event"
    Then continuation is rejected with status "409" and code "operator_cancelled" without effects

  Scenario: Active retained task work prevents a new Plan
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "a running retained task"
    Then continuation is rejected with status "409" and code "reconcile_required" without effects

  Scenario: A retained attempt must release its lease
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "a leased retained attempt"
    Then continuation is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Every retained attempt needs a stop receipt
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "a missing stop receipt"
    Then continuation is rejected with status "409" and code "reconcile_required" without effects

  Scenario: An existing publication requires independent reconciliation
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "a retained publication"
    Then continuation is rejected with status "409" and code "reconcile_required" without effects

  Scenario: An open historical retry event requires resolution
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "an open retry event"
    Then continuation is rejected with status "409" and code "retry_exhausted" without effects

  Scenario: Consumed retry allowance cannot be renewed by continuation
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "a fully consumed historical event"
    Then continuation is rejected with status "409" and code "retry_exhausted" without effects

  Scenario: Spent plan allowance prevents a new Plan
    Given the operator can continue a stopped workflow after its role grant changed
    When the operator submits the inspected continuation with "a spent plan allowance"
    Then continuation is rejected with status "409" and code "retry_exhausted" without effects

  Scenario: Identical replay returns the stored Plan receipt
    Given the operator can continue a stopped workflow after its role grant changed
    When an admitted continuation is sent again with "the original request"
    Then the original Plan receipt returns without additional effects

  Scenario: Reusing the same key with an unrelated note conflicts
    Given the operator can continue a stopped workflow after its role grant changed
    When an admitted continuation is sent again with "a different note"
    Then continuation is rejected with status "409" and code "idempotency_conflict" without effects

  Scenario: An incident cannot enqueue a second Plan under a different key
    Given the operator can continue a stopped workflow after its role grant changed
    When an admitted continuation is sent again with "a new key for the same incident"
    Then continuation is rejected with status "409" and code "continuation_limit" without effects
