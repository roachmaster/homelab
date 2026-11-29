# The full Forge coding-workflow saga, end to end in memory:
# submission, claim, plan, review, implement, publication, merge.
# Real WorkService, CodingWorker, WorkflowCoordinator, and
# PublicationWorker over one shared in-memory store assembled
# from the crates' boot::memory registrations.
# Bindings: tests/bdd_saga_happy_path.rs.

Feature: A task travels the whole saga to completion
  One shared correlation id carries a task from submission to a
  verified merge, with the ordered event stream as the record.

  Scenario: Plan, implement, review, publish, and complete
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the owner can submit a plan task for the project
    When the worker ticks and completes the plan
    And the owner resumes the plan toward implementation
    And the worker ticks and completes the implementation
    And the peer review approves the candidate
    And the publication worker ticks through CI, merge, and post-merge verification
    Then the event stream shows queued, started, awaiting review, resumed, queued, started, awaiting review, and completed in order
    And every event carries the same correlation id
    And the task is completed and the workflow is completed
    And the delivery is merged and verified
    And no lease is left orphaned
