# Native deadline reconciliation, end to end in memory
# (incidents I-2/I-3 family): an implement attempt that stops
# at its deadline leaves the task in needs_reconcile, and only
# a reconciliation receipt witnessing the stop lets the
# coordinator's recovery pass re-queue it — the same approved
# plan, the stopped workspace preserved. Bindings:
# tests/bdd_saga_reconcile.rs.

Feature: A deadline-stopped task reconciles only against its receipt
  The recovery pass scans for reconciled deadline stops on
  every coordinator tick. No receipt, no re-queue: a worker
  that might still be live is never duplicated.

  Scenario: Without a stop proof the task stays in needs reconcile
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a worker can claim an implement task whose attempt stops at its deadline
    And the stopped attempt can lack a reconciliation receipt
    When the coordinator ticks
    Then the task stays in needs reconcile
    And no recovery is recorded

  Scenario: A verified stop proof re-queues the task exactly once
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a worker can claim an implement task whose attempt stops at its deadline
    And a reconciliation receipt can witness the stopped attempt
    When the coordinator ticks
    Then the task is queued again
    And the recovery is recorded against the receipt

  Scenario: Six stopped tasks all reconcile in one pass, each against its own receipt
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And workers can claim six implement tasks whose attempts stop at their deadlines
    And each stopped attempt can hold its own reconciliation receipt
    When the coordinator ticks
    Then all six tasks are queued again
    And six recoveries are recorded, one per receipt
    And no task is lost or duplicated
