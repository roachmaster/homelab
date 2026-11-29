# Implement and peer-review rounds, end to end in memory:
# a defect verdict opens a repair round, and a candidate that
# repeats identically escalates instead of looping forever.
# Bindings: tests/bdd_saga_review_rounds.rs.

Feature: Review verdicts open rounds and repeated candidates escalate
  Each verdict either advances the workflow toward publication
  or queues a bounded repair round. A retry that produces the
  identical candidate digest is recognised and escalated.

  Scenario: A defect verdict queues a repair round that then passes
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete an implementation task that awaits review
    When the peer review returns a defect verdict
    Then the event stream shows resumed and queued for a repair round
    When the worker completes the repair with a changed candidate
    And the peer review approves the candidate
    Then the workflow advances toward publication
    And the rounds share one correlation id

  Scenario: An identical candidate on retry escalates as candidate repeated
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the worker can complete an implementation task that awaits review
    And the worker can produce the identical candidate digest on retry
    When the peer review returns a defect verdict
    And the worker completes the repair round
    Then the workflow escalates with cause candidate repeated
    And no further automatic round is queued
