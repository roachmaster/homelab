# The release orchestration design: main is proven comprehensively,
# a release candidate branch turns a green main commit into stable
# versions, one last integration pass against real externals proves
# them, and the Release branch holds what passed. The CI orchestrator
# then decides whether to deploy the stable versions to the global
# binaries PVC and refresh the agents and the portal, or to wait for
# more queued branches. Bindings: none yet — this file is the
# specification the release work must satisfy.

Feature: Stable versions reach the agents only through a proven release
  Nothing reaches the global binaries PVC by hand. Stable versions
  are built by a release candidate cut from a main commit that passed
  the comprehensive main-stage tests, proven once more against real
  external components, and held on the Release branch. Deployment is
  the CI orchestrator's decision, taken when the release is done.

  Scenario: A release candidate is cut only from a comprehensively proven main
    Given a main commit whose contract and in-memory end-to-end tests passed
    When a release candidate is cut
    Then the candidate branch is created from that main commit
    And a main commit with a failed main stage yields no candidate

  Scenario: The candidate builds the stable versions
    Given a release candidate branch exists
    When the candidate stage runs
    Then the stable versions of the agent binaries and the portal are built from the candidate
    And each stable version is kept under its own version identity

  Scenario: The candidate passes one last integration against real externals
    Given the stable versions are built
    When the candidate's final integration pass runs
    Then the integration tests execute against the real database and the real services
    And a skipped external test fails the candidate
    And a failing external test keeps the stable versions off the Release branch

  Scenario: A proven candidate lands on the Release branch
    Given the candidate's final integration pass succeeded
    When the candidate is promoted
    Then the Release branch holds the candidate's stable versions
    And the Release branch names the main commit they were built from

  Scenario: The orchestrator deploys a completed release
    Given a Release holds stable versions that have not been deployed
    And no branches are queued ahead of the deployment
    When the CI orchestrator takes up the release
    Then the stable versions are published to the global binaries PVC
    And the PVC's "latest" symlink is flipped to the new stable version
    And the agent proxies are refreshed onto the new binaries
    And the portal is refreshed onto the new stable version

  Scenario: The orchestrator waits when more branches are queued
    Given a Release holds stable versions that have not been deployed
    And more branches are queued for integration
    When the CI orchestrator takes up the release
    Then the deployment waits for the queued branches
    And the "latest" symlink keeps pointing at the currently deployed version
    And the queued branches are named as the reason for the wait

  Scenario: A proxy never receives an unreleased binary
    Given a binary version exists only on a feature branch or a candidate
    When a proxy pod starts
    Then the pod copies only what the global PVC's "latest" symlink names
    And the unreleased version is never copied
