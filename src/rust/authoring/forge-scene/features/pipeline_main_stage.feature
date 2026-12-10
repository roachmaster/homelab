# The main stage of the four-stage pipeline: once a change has merged,
# main proves the composed system with contract tests and in-memory
# integration end-to-end tests. Bindings: none yet — the step glue is
# deliberately not built; this file is the specification the pipeline
# work must satisfy.

Feature: The main stage proves the composed system in memory
  Main is where the pieces are proven together: contract tests pin the
  agreements between components, and in-memory integration end-to-end
  tests compose the whole system over doubles, with no real external
  component involved. A failure on main blocks any release candidate.

  Scenario: Contract tests run on main after a merge
    Given a change can merge into main
    When the main pipeline runs
    Then the contract tests run against the merged tree
    And their result is recorded for that main commit

  Scenario: In-memory integration end-to-end tests run on main
    Given the main pipeline can continue after the contract tests pass on main
    When the main pipeline continues
    Then the in-memory integration end-to-end tests run
    And they compose the system over in-memory doubles, not real externals

  Scenario: A contract failure on main blocks the release candidate
    Given a contract test can fail on main
    When promotion is considered
    Then no release candidate is cut from that main commit
    And the failure is reported at the contract layer

  Scenario: An in-memory end-to-end failure on main blocks the release candidate
    Given an in-memory integration end-to-end test can fail on main
    When promotion is considered
    Then no release candidate is cut from that main commit
    And the failure is reported at the integration layer

  Scenario: The main stage reaches the same verdict on any platform
    Given the main pipeline can run on a different host platform
    When the contract and in-memory end-to-end tests complete
    Then the verdict is the same as on the original platform
    And a platform-only failure is treated as a defect, not a deferral
