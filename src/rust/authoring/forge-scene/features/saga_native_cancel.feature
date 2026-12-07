Feature: Active attempt cancellation through the native coding worker
  An active attempt observes an owner cancellation flag carrying a structured
  cause, verifies scope stoppage through the systemd supervisor, publishes
  cancelled with its cause, releases its workspace lease, and allows the
  coordinator to settle the workflow as terminal cancelled.

  Scenario: An active attempt observes cancel requested and settles to terminal cancelled
    Given a native coding worker can share cancellation state with the workflow store
    And an owner cancellation with an operator request cause can arrive while the attempt is running
    When the worker runs the task as the owner cancels it and the coordinator ticks
    Then the task and workflow both settle into terminal cancelled
    And the ordered event stream records cancel requested and cancelled with structured causes under one correlation id
    And the supervisor stop proof is verified and zero workspace leases remain active
