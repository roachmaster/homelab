Feature: Agent proxies use their own feature workspaces
  Source = Agent proxy microservices
  Destination = Per-agent PVCs
  Direction = Unidirectional

  A proxy initiates workspace provisioning and access for its assigned
  feature branch and build cache. Reads return data from its own claim.

  Scenario: A replacement proxy reuses the agent's branch and cache
    Given Forge can bind an agent identity to one feature branch and one persistent claim
    When the proxy starts or K3s replaces its pod
    Then the agent has its assigned branch and binary cache on the same dedicated claim

  Scenario: Workspace authority is scoped to the owning agent
    Given Forge can scope a proxy's volume access to its agent identity
    When the proxy requests another agent's claim
    Then the volume request is denied before that workspace is mounted
