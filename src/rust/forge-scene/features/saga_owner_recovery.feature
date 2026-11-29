# Owner recovery, end to end in memory: a permission block
# escalates and only the owner resumes it, and an exhausted
# workflow can be approved by owner override. Both actions
# record the owner as their actor. Bindings:
# tests/bdd_saga_owner_recovery.rs.

Feature: Blocked and exhausted work recovers only by owner action
  Permission and authority blocks are not retryable failures.
  They wait for the owner, and the owner's action is the
  recorded cause of the recovery.

  Scenario: A permission block escalates with no automatic retry
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can fail with a permission denial
    When the worker ticks
    Then the event stream shows blocked permission
    And no automatic retry is queued

  Scenario: The owner resume re-queues a permission-blocked task
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a permission-blocked task
    When the owner resumes the task
    Then the event stream shows resumed and queued
    And the resume records the owner as its actor

  Scenario: An exhausted workflow approved by owner override proceeds
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can be escalated after its review rounds are exhausted
    When the owner approves the workflow by override
    Then the override is recorded with the owner as its actor
    And the workflow proceeds to implementation
