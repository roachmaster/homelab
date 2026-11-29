# Model-route and quota recovery, end to end in memory: a
# quota-blocked task is judged on its captured attempt, routed
# to its backup model exactly once, or held in a recorded
# quota wait until its reset. Bindings:
# tests/bdd_saga_recovery_routes.rs.

Feature: A quota-blocked task recovers by route or by wait
  The recovery judges the stopped attempt's evidence, never
  the live provider. A route is recorded exactly once, and a
  wait is a recorded state, not a silent retry.

  Scenario: A quota-blocked task is routed to its backup model and resumed
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the primary worker profile can fail with a quota error
    When the coordinator recovers the model route
    Then the task is resumed
    And the route to the backup is recorded

  Scenario: A second route for the same task is refused
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the primary worker profile can fail with a quota error
    And a route can already be recorded for the task
    When the coordinator recovers the model route
    Then the route is refused
    And no second route is recorded

  Scenario: A quota wait is recorded while the reset is out of reach
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the primary worker profile can fail with a quota error
    When the quota wait is checked
    Then the task waits for its allowance
    And the wait is recorded exactly once
