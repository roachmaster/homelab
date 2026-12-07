# Jenkins boot module registration, optional store ordering, and in-memory doubles.
# Bindings: runtime/forge-ci-common/tests/bdd_boot.rs.

Feature: Jenkins boot module validates config and wires in-memory doubles
  The Jenkins boot module validates endpoints and loopback bounds without I/O,
  enforces optional store ordering at freeze, and drives client, emitter, and
  filesystem IoClients over in-memory doubles.

  Scenario: Freezing Jenkins with store required fails when store is absent
    Given the Jenkins boot group needs a store binding when store persistence is enabled
    When Jenkins is staged alone with store required and frozen
    Then freeze fails because the store binding is missing

  Scenario: Registration defers config-file checks until factory creation
    Given the Jenkins boot module can validate file paths without touching disk
    When Jenkins is staged with a nonexistent absolute config path
    Then staging succeeds while provisioning factory creation reports a construction error

  Scenario: Component registration drives client, emitter, and filesystem doubles
    Given the Jenkins boot module can wire transport, emitter, and filesystem doubles
    When Jenkins is registered with in-memory doubles and each provider executes a request
    Then the controller info, dispatch status, and config bytes are all returned
