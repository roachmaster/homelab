# The agent proxy distribution design: a proxy pod is the shared base
# container and nothing else. Version selection lives in one symlink
# in a global PVC, never in a pin in a chart, because a hardcoded
# commit or checksum in the chart blocks the pod every time the thing
# it names moves. Bindings: none yet — this file is the specification
# the proxy chart simplification must satisfy.

Feature: Agent proxies start from the base container and the global binaries PVC
  Every agent proxy runs the same digest-pinned base image carrying
  the basic Rust tools. At startup the pod brings its own workspace
  and its own binaries up to date by copying, not by proving pins:
  it fetches the latest of its feature branch and of main, and it
  copies the latest stable agent binaries from the global PVC into
  its own long-term PVC.

  Background:
    Given the global binaries PVC holds the stable agent binaries in versioned directories
    And a symlink named "latest" in the global PVC points at the current stable version

  Scenario: A proxy pod is only the base container
    Given an agent proxy release for any agent
    When its pod is created
    Then the pod runs the shared base image with the basic Rust tools
    And no per-agent image is built for the proxy

  Scenario: Startup fetches the feature branch's latest version
    Given the proxy's feature branch has advanced since the pod last started
    When the proxy pod starts
    Then the pod fetches the feature branch from the seed
    And the workspace checkout fast-forwards to the branch's latest version
    And no recorded commit is consulted to approve the move

  Scenario: Startup fetches main's latest version without merging it
    Given main has advanced since the pod last started
    When the proxy pod starts
    Then the pod fetches main's latest version into the workspace
    And the feature branch checkout is not merged with main
    And a main that would not merge cleanly does not block the startup

  Scenario: Startup copies the latest stable binaries through the symlink
    Given the global PVC's "latest" symlink points at a stable version
    When the proxy pod starts
    Then the pod copies the agent binaries the symlink resolves to
    And the copies land in the pod's own long-term PVC
    And the running agent binary is the pod's own copy, not the shared one

  Scenario: Publishing a new stable version does not change running proxies
    Given a new stable version directory is published to the global PVC
    And the "latest" symlink still points at the previous version
    When a proxy pod starts
    Then the pod copies the version the symlink names
    And the unpublished version is not copied

  Scenario: Flipping the symlink is the whole binary upgrade
    Given the "latest" symlink is flipped to a newer stable version
    When a proxy pod next starts
    Then the pod copies the newer version's binaries
    And no chart value, checksum, or pin changes anywhere

  Scenario: A moved branch tip never blocks a proxy startup
    Given the feature branch tip moved after the chart was last edited
    When the proxy pod starts
    Then the pod starts on the new tip
    And no exact-commit value in the chart or values is checked first

  Scenario: A proxy runs only unit and in-memory tests
    Given the proxy workspace is checked out on its feature branch
    When the proxy's branch-stage checks run
    Then the unit tests run
    And the in-memory tests run
    And no test against a real external component runs in the proxy
