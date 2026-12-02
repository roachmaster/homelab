Feature: Native worker recovery after quota, permission, and auth blocks
  A native coding worker records real quota cooldowns that withhold the
  exhausted primary model until the coordinator selects a ready backup model,
  while permission and authentication blocks never silently retry and require
  explicit owner resumption.

  Scenario: Quota exhaustion activates provider cooldown and shifts execution to the backup model
    Given a native worker with a primary and backup model can share state with the workflow store
    And the scripted coding runner can fail with provider quota exhaustion and then finish on the backup model
    When the worker runs the primary plan task and hits provider quota exhaustion
    And the worker polls again during the active cooldown window
    And the workflow store approves backup model recovery and the worker polls again
    Then the primary model stays withheld during cooldown with zero extra primary claims
    And the backup model attempt completes to awaiting review under one correlation id
    And the ordered event stream records quota blocked then resumed then awaiting review with zero leaked leases

  Scenario: A permission block skips automatic recovery until the owner resumes the task
    Given a native worker with a primary and backup model can share state with the workflow store
    And the scripted coding runner can report a permission block and then finish after owner resumption
    When the worker runs the task and records a permission block
    And the workflow store evaluates automatic recovery before owner action
    And the owner resumes the blocked task and the worker polls again
    Then no automatic recovery action is recorded while the task stays permission blocked
    And the resumed attempt completes to awaiting review under one correlation id
    And the ordered event stream records blocked permission then resumed then awaiting review with zero leaked leases

  Scenario: An authentication block escalates without silent retry until the owner resumes the task
    Given a native worker with a primary and backup model can share state with the workflow store
    And the scripted coding runner can report an expired authentication block and then finish after owner resumption
    When the worker runs the task and records an authentication block
    And the workflow store evaluates automatic recovery before owner action
    And the owner resumes the blocked task and the worker polls again
    Then no automatic recovery action is recorded while the task stays authentication blocked
    And the resumed attempt completes to awaiting review under one correlation id
    And the ordered event stream records blocked auth then resumed then awaiting review with zero leaked leases
