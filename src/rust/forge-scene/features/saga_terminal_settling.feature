# Terminal transitions settle the read side, end to end in
# memory. Standing rule: the portal shows no stale display —
# when a workflow reaches a terminal transition, its open
# retry events close in the same transition and no projection
# still shows the work in progress. (Completion settling —
# the final review approval — binds with the review-rounds
# family.) Bindings: tests/bdd_saga_terminal_settling.rs.

Feature: A terminal transition settles projections and closes open retry events
  Escalation and cancellation are not just states in the
  store; they are the moment every open thread of the
  workflow is closed and every projection agrees.

  Scenario: Escalation closes open retry events and the read model shows the escalation
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can hold a failed task with an open retry event
    When the coordinator ticks
    Then the open retry event is closed
    And the workflow shows escalated with its reason
    And no projection shows the task in progress

  Scenario: Cancellation closes open retry events and the read model shows cancelled
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can hold a cancelled root task with an open retry event
    When the coordinator ticks
    Then the open retry event is closed
    And the read model shows the task as cancelled
    And no projection shows the task in progress

  Scenario: Completion closes open retry events and emits a terminal completed event
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can finish merge verification while holding an open retry event
    When the coordinator settles the completed workflow
    Then the open retry event is closed
    And the event stream records completed under the root correlation id and no projection shows the task in progress
