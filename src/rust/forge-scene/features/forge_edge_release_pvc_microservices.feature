Feature: Forge microservices stage released artifacts on their own PVCs
  Source = Shared release artifact PVC
  Destination = Forge microservices
  Direction = Unidirectional

  Each service consumes the published artifact for its role after the
  release-ready event and copies it to its own persistent claim.

  Scenario: A service activates the verified artifact for its declared role
    Given a service can select its artifact by release version and role
    When the service receives the release-ready event for a newer published version
    Then the service verifies the local copy, activates it from its own PVC, and reports readiness

  Scenario: A failed copy preserves the running release and enters retry
    Given a service can stage a new artifact separately from the current version
    When copying or verifying the requested artifact fails
    Then the service reports the staging failure to Forge for retry and keeps serving its last healthy version
