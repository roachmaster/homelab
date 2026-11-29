# Implement and peer-review rounds, end to end in memory:
# a defect verdict opens a repair round, and a repair lineage
# that stagnates on the identical candidate spends its budget
# and escalates instead of looping forever.
# Bindings: tests/bdd_saga_review_rounds.rs.

Feature: Review verdicts open rounds and repeated candidates escalate
  Each verdict either advances the workflow toward publication
  or queues a bounded repair round. A retry that produces the
  identical candidate is recognised through the recorded
  stagnation evidence, and the spent budget escalates.

  Scenario: A defect verdict queues a repair round that then passes
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete an implementation task that awaits review
    When the peer review returns a defect verdict and the repair round then passes review
    Then a repair task is queued and the workflow is in phase repair
    And the workflow advances toward publication
    And the rounds share one workflow

  Scenario: An identical candidate on retry escalates as the budget is spent
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete an implementation task that awaits review
    And the worker can produce the identical candidate digest on retry
    When the peer review returns a defect verdict
    And the worker completes the repair round
    Then the workflow escalates as the repair budget is spent
    And no further automatic round is queued
