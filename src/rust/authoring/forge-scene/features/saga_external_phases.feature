# The external phase machine beyond admission, end to end
# in memory: the admitted workflow consumes the author's
# artifacts, the reviewer's bound verdicts, and the trusted
# delivery actions (source, prepare, verify, merge) whose
# completions the binding scripts the way the delivery
# daemon lands them. Bindings:
# tests/bdd_saga_external_phases.rs.

Feature: An external workflow travels its phases to a verified merge
  Each phase consumes exactly the evidence bound to it: the
  immutable artifact, the review target and verdict, the
  prepared candidate, the Jenkins receipt, and the merge
  receipt.

  Scenario: An approved plan review queues the implementation
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task
    When the author publishes the plan and the source action completes
    And the reviewer approves the plan
    Then the workflow is in phase implement
    And an implementation task is queued for the author

  Scenario: A revised plan review queues a bounded revision
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task
    When the author publishes the plan and the source action completes
    And the reviewer revises the plan
    Then the workflow is in phase plan revision
    And a new plan task is queued with the revision counted

  Scenario: An approved candidate merges and completes the workflow
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task
    When the saga runs through plan approval, preparation, code approval, checks, and merge
    Then the workflow is completed
    And the root task is completed
    And the merge receipt names the candidate commit
    And the ordered event stream records a terminal completed event under the workflow correlation id

  Scenario: Completed verification without confirmed cleanup refuses the merge
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task
    When verification completes without confirmed process cleanup
    Then the workflow escalates without entering merging

  Scenario: Failed verification without confirmed cleanup escalates without repair
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the external workflow can admit a plan task
    When verification fails without confirmed process cleanup
    Then the workflow escalates without admitting a repair task
