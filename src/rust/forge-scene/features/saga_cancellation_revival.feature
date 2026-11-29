# Cancellation and revival, end to end in memory. Incident
# basis: releasing a claimed task failed it and cancelled the
# workflow's eleven other open tasks in the same second; that
# cascade is pinned here as asserted behavior so it can never
# change silently. Cancelled tasks are terminal, and revival
# supersedes them into a fresh lineage.
# Bindings: tests/bdd_saga_cancellation_revival.rs.

Feature: Cancellation is caused, terminal, and revival supersedes
  Every cancellation carries a cause. A queued task cancels
  immediately; a running task cancels only on a verified stop;
  a cancelled task is never resumed in place.

  Scenario: A queued task cancels immediately with its cause
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a queued unclaimed task
    When the owner cancels the task with a cause
    Then the event stream shows cancelled carrying the cause
    And the task is terminal

  Scenario: A cancellation without a cause is rejected
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a queued unclaimed task
    When the owner cancels the task without a cause
    Then the cancellation is rejected
    And the task stays queued

  Scenario: A running task cancels on a verified stop proof
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a worker can claim and start a task
    And the supervisor double can report a verified stop proof
    When the owner cancels the task with a cause
    And the coordinator ticks
    Then the event stream shows cancel requested and cancelled carrying the cause

  Scenario: Revival supersedes a cancelled task into a fresh lineage
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a terminally cancelled task
    When the owner revives the task
    Then a superseding task is queued in a fresh lineage
    And the original task stays terminal cancelled

  Scenario: Failing one claimed task cancels the workflow's open tasks in the same transition
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a workflow with one claimed task and eleven open tasks
    When the claimed task is failed through release semantics
    Then the claimed task is failed
    And all eleven open tasks are cancelled in the same transition
    And the workflow is terminal
