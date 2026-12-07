Feature: Kubernetes and Helm capability operates safely over typed clients
  Bootstrap stages cluster and Helm configurations without I/O, header-routed dispatch
  enforces namespace and mutation admission before running commands, and bounded CLI
  workflows verify contracts and ephemeral smoke cleanups without shell wrappers.

  Scenario: Bootstrap freezes only when process provisioning precedes k8s registration
    Given composition can stage cluster and Helm configuration without side effects
    When bootstrap validates the registry with and without process provisioning
    Then missing process provisioning fails freeze validation immediately
    And full registration exposes singleton k3s and Helm clients

  Scenario: Disallowed namespaces and unauthorized mutations fail admission with zero I/O
    Given a frozen dispatch bridge may enforce caller namespace and mutation rules
    When callers request status in a forbidden namespace or mutation without authority
    Then admission rejects both requests before executing any command

  Scenario: Safe Helm deploy runs dry-run preflight and aborts live apply on preflight failure
    Given Helm upgrade operations can enforce a dry-run preflight check
    When a preflight render fails during a live upgrade request
    Then the workflow stops with a command failure without mutating the cluster

  Scenario: Ephemeral smoke checks the service endpoints and confirms namespace deletion
    Given live smoke workflows need explicit opt-in, contract validation, and cleanup
    When an opted-in smoke run checks health probes and encounters a late failure
    Then Helm uninstall and namespace deletion still execute and fail closed if cleanup fails

  Scenario: Recorded cluster fixture drives the end-to-end smoke workflow in memory
    Given a recorded cluster fixture can emulate Mission Control without external tooling
    When the smoke workflow deploys the chart and verifies live service endpoints
    Then the report confirms healthy pods, service contracts, and clean teardown
