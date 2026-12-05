Feature: Agent proxies copy stable binaries from the shared binaries PVC
  Source = Shared agent binaries PVC
  Destination = Agent proxy microservices
  Direction = Unidirectional

  The shared binaries PVC exposes versioned Forge and vendor CLI binaries
  behind an atomic "latest" symlink. Proxies mount it read-only and copy
  the resolved version onto their own persistent claims.

  Scenario: Proxy copies the version resolved by the latest symlink onto its local PVC
    Given an agent proxy can mount the shared agent binaries PVC read-only alongside its own writable PVC
    When the proxy starts and resolves the "latest" symlink
    Then the proxy copies the verified binaries onto its own PVC and executes its local copy

  Scenario: Proxy cannot modify the shared binaries PVC or symlink
    Given Kubernetes can enforce a read-only mount for the shared agent binaries PVC on every proxy pod
    When a process inside an agent proxy attempts to overwrite a shared binary or repoint "latest"
    Then the write is refused before altering the shared binaries volume
