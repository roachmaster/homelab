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
  the basic Rust tools. The global binaries PVC holds stable Forge
  proxy and vendor agent CLI binaries in versioned directories behind
  one atomic symlink named "latest". At startup the pod brings its
  own binaries up to date by copying into its own long-term PVC
  rather than proving chart pins.

  Scenario: A proxy pod is only the base container
    Given Forge can deploy an agent proxy release for any configured agent
    When Kubernetes creates the agent proxy pod
    Then the pod runs the shared digest-pinned base image with the basic Rust tools
    And no per-agent container image is built for the proxy

  Scenario: The deployment configuration knows only the agent and its branch
    Given Forge can read an agent proxy deployment declaration
    When the proxy release configuration is inspected
    Then the declaration names only the agent identity and its assigned feature branch
    And the declaration records no source commit, CLI path, or binary checksum pin

  Scenario: Startup copies the latest stable binaries atomically through the symlink
    Given the global binaries PVC can expose versioned agent and proxy binaries behind a "latest" symlink
    And the proxy pod can stage files onto its own long-term PVC
    When the proxy pod starts
    Then the pod copies the stable Forge and agent CLI binaries resolved by "latest" via a temporary path and atomic rename
    And the pod verifies the copied bytes against the selected version directory manifest before execution
    And the running process executes its own local PVC copy rather than the shared global PVC file

  Scenario: Publishing a new stable version does not change running proxies
    Given a publisher can write a new version directory to the global binaries PVC before updating "latest"
    When a proxy pod starts while "latest" still targets the previous stable directory
    Then the pod copies the version named by the "latest" symlink
    And the unpromoted version directory is ignored and running proxy pods continue undisturbed

  Scenario: Flipping the symlink is the whole binary upgrade
    Given an operator or release job can atomically repoint the "latest" symlink to a newer verified directory
    When a proxy pod next starts or refreshes its binary between tasks
    Then the pod stages and runs the newer version's binaries on its own PVC
    And no Helm chart value, checksum field, or commit pin changes anywhere

  Scenario: Unreadable global binaries fall back to a previously staged local copy
    Given a returning proxy pod can retain its last verified binaries on its own long-term PVC
    When the proxy pod restarts while the global "latest" target is unreadable or missing
    Then a returning pod starts from its existing verified local PVC copy and records a degraded binary refresh warning
    And a brand-new pod with no prior local copy fails startup closed before accepting work

  Scenario: A moved branch tip never blocks a proxy startup
    Given an assigned feature branch can advance after the Helm release was installed
    When the proxy pod starts after the branch tip has moved
    Then the pod starts cleanly on the current branch state
    And no exact-commit value in the chart or values file is consulted first

  Scenario: A proxy runs all offline hermetic branch checks without external services
    Given the proxy can execute branch-stage verification inside its persistent workspace
    When the proxy runs its required branch-stage checks
    Then formatting, repository architecture guards, compilation, unit tests, component tests, and in-memory suites run with line coverage above 85 percent
    And no test requiring a live external service or real browser runs inside the proxy
