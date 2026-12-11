Feature: Release orchestrator orders restarts and rolls back a failed boot

  Scenario: Dependency order drains and boots services from the owned latest slice
    Given the release orchestrator can hold restart requests until each prerequisite service is ready
    When restart requests for pg-proxy, event-relay, and portal arrive in one wave
    Then the deployments restart in dependency order and each readiness watch passes before the next service boots

  Scenario: Readiness watch settles an activated service without reverting the owned slice
    Given the release orchestrator can watch a deployment readiness probe within its restart bound
    When a single service restart request becomes ready inside the bound
    Then the service is activated on the requested version and no defect or rollback is recorded

  Scenario: Startup failure reverts the owned latest pointer and files a release defect
    Given the release orchestrator can revert an owned slice when a new pod fails its readiness probe
    When a service restart request exceeds the readiness bound
    Then latest points at the previous version within the bound and one release defect is filed
