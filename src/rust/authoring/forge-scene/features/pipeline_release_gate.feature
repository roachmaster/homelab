# The release gate of the four-stage pipeline: before anything is
# released to the portal or as the binaries used in the PATH, one full
# end-to-end test runs against the artifact that actually ships.
# Bindings: none yet — the step glue is deliberately not built; this
# file is the specification the pipeline work must satisfy.

Feature: Release is gated on a full end-to-end test of the shipped artifact
  The deliverable is the artifact, not the source tree. The final gate
  runs the full end-to-end test against the built portal and the
  installed binaries, and nothing releases on the strength of a
  source-tree pass.

  Scenario: The full end-to-end test runs against the built portal
    Given a release candidate can enter the release gate after passing the real-external stage
    When the release gate runs
    Then the full end-to-end test exercises the built portal
    And the source tree is not the thing under test

  Scenario: The full end-to-end test runs against the binaries used in the PATH
    Given a release candidate can enter the release gate after passing the real-external stage
    When the release gate runs
    Then the full end-to-end test exercises the binaries as installed in the PATH
    And it invokes them the way a user of the release would

  Scenario: A failing artifact end-to-end test blocks the release
    Given the full end-to-end test can fail against the built artifact
    When the release gate reports its result
    Then the release does not proceed
    And a green source tree does not override the artifact failure

  Scenario: The release proceeds only after the artifact end-to-end passes
    Given the full end-to-end test can pass against the portal build and the PATH binaries
    When the release gate completes
    Then the release proceeds
    And the passing artifact is the artifact that ships
