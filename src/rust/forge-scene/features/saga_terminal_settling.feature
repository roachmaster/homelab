# Terminal transitions settle the read side, end to end in
# memory. Standing rule: the portal shows no stale display —
# when a task reaches a terminal state, its open retry events
# close and the read model reflects the terminal state in the
# same transition.
# Bindings: tests/bdd_saga_terminal_settling.rs.

Feature: A terminal transition settles projections and closes open retry events
  Completed, failed, and cancelled are not just states in the
  store; they are the moment every open thread of the task is
  closed and every projection agrees.

  Scenario: Completion closes open retry events and the read model shows completed
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a task can hold an open retry event from an earlier failed attempt
    When the task completes
    Then the open retry event is closed
    And the read model shows the task as completed
    And no projection shows the task in progress

  Scenario: Cancellation closes open retry events and the read model shows cancelled
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a task can hold an open retry event from an earlier failed attempt
    When the owner cancels the task with a cause
    Then the open retry event is closed
    And the read model shows the task as cancelled
    And no projection shows the task in progress
