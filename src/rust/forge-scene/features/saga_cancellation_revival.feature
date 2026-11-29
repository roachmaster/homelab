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
    Given an in-memory Forge assembled from boot memory doubles
    And a task is queued and unclaimed
    When the owner cancels the task with a cause
    Then the event stream shows cancelled carrying the cause
    And the task is terminal

  Scenario: A cancellation without a cause is rejected
    Given an in-memory Forge assembled from boot memory doubles
    And a task is queued and unclaimed
    When the owner cancels the task without a cause
    Then the cancellation is rejected
    And the task stays queued

  Scenario: A running task cancels on stop proof and revival supersedes it
    Given an in-memory Forge assembled from boot memory doubles
    And a worker has claimed and started a task
    When the owner cancels the task with a cause
    Then the event stream shows cancel requested carrying the cause
    When the supervisor double reports a verified stop proof
    And the coordinator ticks
    Then the event stream shows cancelled carrying the cause
    When the owner revives the task
    Then a superseding task is queued in a fresh lineage
    And the original task stays terminal cancelled

  Scenario: Failing one claimed task cancels the workflow's open tasks in the same transition
    Given an in-memory Forge assembled from boot memory doubles
    And a workflow holds one claimed task and eleven open tasks
    When the claimed task is failed through release semantics
    Then the claimed task is failed
    And all eleven open tasks are cancelled in the same transition
    And the workflow is terminal
