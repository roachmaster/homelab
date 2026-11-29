# Reconcile and stop-proof supervision, end to end in memory.
# Incident basis: six continuation plan tasks hit
# needs_reconcile inside a minute; none was lost and none may
# be claimed twice.
# Bindings: tests/bdd_saga_reconcile.rs.

Feature: An interrupted task reconciles only on a verified stop proof
  A crashed or expired lease puts the task into needs
  reconcile. It returns to the queue only when the supervisor
  proves the old worker is stopped, and it is never claimed
  by two workers at once.

  Scenario: Without a stop proof the task stays in needs reconcile
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a worker can claim a task whose lease expires without a finish
    And the supervisor double can report the worker process still live
    When the coordinator ticks
    Then the task stays in needs reconcile
    And no second claim is admitted

  Scenario: A verified stop proof re-queues the task exactly once
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a worker can claim a task whose lease expires without a finish
    And the supervisor double can report a verified stop proof
    When the coordinator ticks
    Then the event stream shows the task queued again
    And exactly one active claim exists for the task

  Scenario: Many interrupted tasks reconcile without loss or double claims
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And workers can claim six tasks and all stop without finishing
    When the leases expire and the coordinator ticks with stop proofs verified
    Then all six tasks are in needs reconcile and then queued again
    And no task is lost
    And no task holds two active claims
