# External-workflow admission, end to end in memory: the
# muse-db surface. A managed plan task is enrolled, its
# workflow created in the plan phase, and the author
# assignment enqueued with the immutable v2 claim context.
# Bindings: tests/bdd_saga_external_admission.rs.

Feature: A managed plan task is admitted to the external workflow
  Admission is the external saga's first transition: only a
  queued plan task owned by the policy's author profile is
  enrolled, exactly once, and the admitted workflow then
  waits for its external author.

  Scenario: Admission enrolls the task and enqueues the author assignment
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a queued plan task for the external author
    When the external workflow admits the task
    Then a workflow exists in phase plan
    And the author assignment carries the v2 claim context for the plan stage
    And the assignment instructions name the author's feature branch
    And the event stream shows the admission checkpoint

  Scenario: A plan task for another profile is never enrolled
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a queued plan task for another agent profile
    When discovery runs
    And the external workflow admits the task
    Then no workflow is created
    And no assignment exists
    And the admission is refused

  Scenario: An admitted workflow waits for its external author
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the store can hold a queued plan task for the external author
    And the external workflow can admit the task
    When the external workflow ticks
    Then nothing changes
    And the workflow is still in phase plan
    And exactly one assignment exists
