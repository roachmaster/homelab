# Submission admission against the live pins, end to end in
# memory. Incident basis: two real submissions died on dispatch
# with 409 result_mismatch — one on a base_revision main had
# already moved past, one on a stale policy digest.
# Bindings: tests/bdd_saga_submission_pins.rs.

Feature: Submission is admitted only on current pins
  A submission pins the base revision and the policy digest.
  Stale pins are rejected before any event is written, and a
  refreshed submission is admitted cleanly.

  Scenario: A submission on a stale base revision is rejected with no events
    Given an in-memory Forge assembled from boot memory doubles
    And main has advanced past the base revision a new submission pins
    When the submission is presented
    Then the submission is rejected as a result mismatch
    And the event stream is empty

  Scenario: A submission on a stale policy digest is rejected with no events
    Given an in-memory Forge assembled from boot memory doubles
    And the policy digest has rotated since a new submission was prepared
    When the submission is presented
    Then the submission is rejected as a result mismatch
    And the event stream is empty

  Scenario: A refreshed submission is admitted and queued
    Given an in-memory Forge assembled from boot memory doubles
    And a submission was rejected on a stale pin
    When the submission is refreshed to the current base and digest and presented again
    Then the submission is admitted
    And the event stream shows queued with a fresh correlation id
