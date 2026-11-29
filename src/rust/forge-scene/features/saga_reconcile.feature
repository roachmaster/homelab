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

  Scenario: A lease expiry reconciles after the stop proof and the task is re-queued
    Given an in-memory Forge assembled from boot memory doubles
    And a worker has claimed a task and its lease expires without a finish
    And the supervisor double first reports the worker process still live
    When the coordinator ticks
    Then the task stays in needs reconcile
    And no second claim is admitted
    When the supervisor double reports a verified stop proof
    And the coordinator ticks
    Then the event stream shows the task queued again
    And exactly one active claim exists for the task

  Scenario: Many interrupted tasks reconcile without loss or double claims
    Given an in-memory Forge assembled from boot memory doubles
    And six tasks are claimed by workers that all stop without finishing
    When the leases expire and the coordinator ticks with stop proofs verified
    Then all six tasks are in needs reconcile and then queued again
    And no task is lost
    And no task holds two active claims
