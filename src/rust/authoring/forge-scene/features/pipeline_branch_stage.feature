# The branch stage of the four-stage pipeline: format, imports, compile,
# unit tests, then component tests, and only then a merge. Bindings: none
# yet — the step glue is deliberately not built; this file is the
# specification the pipeline work must satisfy.

Feature: The branch stage proves a change before it merges
  A branch earns its merge in order: formatting first, then the imports
  and pub-use check, then compilation, then unit tests over pure logic,
  then component tests over the port boundaries. Nothing merges on a
  partial pass.

  Scenario: Formatting runs before every other branch check
    Given a branch can carry a change ready for verification
    When the branch pipeline starts
    Then the format check runs first
    And a formatting failure stops the pipeline before compilation

  Scenario: The imports and pub-use check runs before compilation
    Given a branch can carry a change ready for verification
    When the format check has passed
    Then the imports and pub-use check runs before compilation
    And a call to an out-of-scope struct or instance fails the check

  Scenario: Compilation runs before any test layer
    Given the branch pipeline can advance after the format and imports checks pass
    When the branch pipeline continues
    Then the workspace compiles before unit or component tests run
    And a compilation failure stops the pipeline before any test

  Scenario: Unit tests run before component tests
    Given the branch pipeline can run tests after the change compiles
    When the test layers run on the branch
    Then unit tests over the pure logic run first
    And component tests over the port boundaries run after them

  Scenario: A failing unit test blocks the merge
    Given a unit test can fail on the branch
    When the branch pipeline reports its result
    Then the change does not merge
    And the failure is reported at the unit layer

  Scenario: A failing component test blocks the merge
    Given a component test can fail after the unit tests pass
    When the branch pipeline reports its result
    Then the change does not merge
    And the failure is reported at the component layer

  Scenario: Out-of-memory tests do not run on a branch
    Given a suite needs a real database, a headless browser, or a message broker
    When the branch pipeline runs
    Then that suite does not run on the branch
    And it is reserved for the main and release-candidate stages

  Scenario: A run that silently skips tests is not green
    Given a branch test run can report success
    When a test in the run was skipped without being reported
    Then the run is not accepted as green
    And the change does not merge on that run

  Scenario: The merge happens only after every branch check passes
    Given format, imports, compilation, unit tests, and component tests can all pass
    When the branch pipeline completes
    Then the change merges into main
    And no earlier stage was skipped to reach the merge
