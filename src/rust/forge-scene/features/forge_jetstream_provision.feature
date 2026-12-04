Feature: Forge applies declared broker topology through scoped I/O
  Scenario: A valid declaration uses the private Service and its administrator identity
    Given Forge can resolve the broker from Kubernetes and validate its topology
    When the topology command receives the tracked declaration
    Then the broker receives the declared policies and the operator sees only the consumer counts

  Scenario: A public Service is rejected before credential lookup
    Given Forge can inspect the Service exposure before acquiring credentials
    When the discovered broker is exposed as a NodePort
    Then Forge rejects the endpoint and the credential and broker ports have no calls

  Scenario: An invalid topology produces no infrastructure effects
    Given Forge can validate stream policy and consumer names from YAML
    When the declaration lists the same task pool twice
    Then validation fails before the Kubernetes and broker ports receive a request
