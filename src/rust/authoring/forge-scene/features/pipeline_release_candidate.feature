# The release-candidate stage of the four-stage pipeline: the same
# integration tests that ran in memory on main now run against real
# external components — the real database and the real microservices.
# Bindings: none yet — the step glue is deliberately not built; this
# file is the specification the pipeline work must satisfy.

Feature: A release candidate is proven against real external components
  A release candidate is cut only from a main commit whose main-stage
  checks passed. Its integration tests run against the real database
  and the real microservices, because an in-memory pass cannot prove
  the real thing works.

  Scenario: A candidate is cut only from a main commit that passed the main stage
    Given a main commit can pass its contract and in-memory end-to-end tests
    When a release candidate is cut
    Then the candidate is built from that main commit
    And a main commit with a failed main stage yields no candidate

  Scenario: Integration tests run against the real database
    Given a release candidate can run its integration suite
    When its integration tests run
    Then the database integration tests execute against a real database
    And no in-memory double stands in for the database

  Scenario: Integration tests run against real microservices
    Given a release candidate can run its integration suite
    When its integration tests run
    Then the service integration tests execute against the real microservices
    And their real responses are the evidence, not recorded ones

  Scenario: A skipped external test fails the candidate
    Given an external integration test can be part of the candidate stage
    When that test is skipped instead of executed
    Then the candidate stage fails
    And the skip is reported as a failure, never as a pass

  Scenario: A failing real-external test blocks the release
    Given a real database or microservice test can fail for the candidate
    When the candidate stage reports its result
    Then the candidate is not released
    And the failure names the external component that failed
