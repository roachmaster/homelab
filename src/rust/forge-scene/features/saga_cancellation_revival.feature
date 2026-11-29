# Cancellation and revival, end to end in memory. Cancelled
# is terminal and every cancellation carries a cause from the
# closed cause set; a workflow a person cancelled is never
# revived, while an escalated workflow revives into a fresh
# superseding task. (The release() cascade from incident I-2
# lives at the SQL layer: features/saga_release_cascade
# .feature.) Bindings: tests/bdd_saga_cancellation_revival.rs.

Feature: Cancellation is caused and terminal, and revival supersedes
  A queued task cancels immediately; a task with a live
  attempt is first marked cancel requested; revival never
  reopens a person-cancelled workflow.

  Scenario: A queued task cancels immediately with its cause
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task for its author
    When the owner cancels the task with a cause
    Then the cancellation receipt is recorded
    And the event stream shows cancelled carrying the cause
    And the task is terminal

  Scenario: A cancellation with an unknown cause is rejected
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task for its author
    When the owner cancels the task with an unknown cause
    Then the cancellation is rejected
    And the task stays queued

  Scenario: A task with a live attempt is marked cancel requested, not yet cancelled
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task for its author
    And the author's attempt can be live
    When the owner cancels the task with a cause
    Then the task is marked cancel requested
    And the workflow phase is cancelled

  Scenario: Revival supersedes an escalated workflow into a fresh task
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can be escalated and disabled with an approved plan
    When the owner revives the workflow
    Then a superseding task is queued with a fresh identity
    And the workflow is enabled in phase implement
    And the revival is recorded

  Scenario: A workflow a person cancelled is never revived
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And a workflow can be escalated and disabled with an approved plan
    And a person can have cancelled work in the workflow
    When the owner revives the workflow
    Then the revival is refused as operator cancelled
    And no superseding task is created
