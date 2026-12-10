# The agent proxy distribution design: a proxy pod is the shared base
# container and nothing else. Version selection lives in one symlink
# in a global PVC, never in a pin in a chart, because a hardcoded
# commit or checksum in the chart blocks the pod every time the thing
# it names moves. The deployment configuration knows only the agent
# identity and its assigned feature branch. Workspace synchronization
# itself — the rebase onto main and who repairs its conflicts — is
# specified in agent_proxy_workspace_sync.feature. Bindings: none
# yet — this file is the specification the proxy chart
# simplification must satisfy.

Feature: Agent proxies start from the base container and the global binaries PVC
  Every agent proxy runs the same digest-pinned base image carrying
  the basic Rust tools. At startup the pod brings its own workspace
  and its own binaries up to date by copying, not by proving pins:
  it syncs its workspace with the latest main and its feature
  branch, and it copies the latest stable agent binaries from the
  global PVC into its own long-term PVC.

  Scenario: A proxy pod is only the base container
    Given an agent proxy release for any agent
    When its pod is created
    Then the pod runs the shared base image with the basic Rust tools
    And no per-agent image is built for the proxy

  Scenario: The deployment configuration knows only the agent and its branch
    Given an agent proxy release is configured
    When the configuration is read
    Then it names the agent identity
    And it names the agent's assigned feature branch
    And it records no source commit for the workspace or the binaries

  Scenario: Startup copies the latest stable binaries through the symlink
    Given the global binaries PVC holds the stable agent binaries in versioned directories
    Given the global PVC's "latest" symlink points at a stable version
    When the proxy pod starts
    Then the pod copies the agent binaries the symlink resolves to
    And the copies land in the pod's own long-term PVC
    And the running agent binary is the pod's own copy, not the shared one

  Scenario: Publishing a new stable version does not change running proxies
    Given the global binaries PVC holds the stable agent binaries in versioned directories
    Given a new stable version directory is published to the global PVC
    And the "latest" symlink still points at the previous version
    When a proxy pod starts
    Then the pod copies the version the symlink names
    And the unpublished version is not copied

  Scenario: Flipping the symlink is the whole binary upgrade
    Given the global binaries PVC holds the stable agent binaries in versioned directories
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
