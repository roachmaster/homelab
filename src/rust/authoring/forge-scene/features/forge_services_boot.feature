# Services boot module registration and systemd manager in-memory double.
# Bindings: infrastructure/forge-host/src/services/tests/bdd_boot.rs.

Feature: Services boot module wires systemd manager over in-memory doubles
  The services boot module validates unit paths without touching disk, defers
  directory checks until factory creation, and reports unit state from memory.

  Scenario: Registration defers unit directory checks until factory creation
    Given the services boot module can validate paths without touching disk
    When services is staged with a nonexistent unit directory
    Then staging succeeds while manager factory creation reports a construction error

  Scenario: Component registration queries seeded unit properties in memory
    Given the services boot module can wire an in-memory manager double
    When services is registered with a memory double and queries a unit status
    Then the active unit properties are returned
