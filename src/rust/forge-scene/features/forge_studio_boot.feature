# Studio boot module registration and in-memory store/artifact doubles.
# Bindings: forge-studio/tests/bdd_boot.rs.

Feature: Studio boot module wires store and artifact IoClients over doubles
  The Studio boot module validates paths purely, defers directory verification
  until factory creation, and serves builds and preview files from memory.

  Scenario: Registration defers artifact directory checks until factory creation
    Given the Studio boot module can validate paths without touching disk
    When Studio is staged with a nonexistent artifact directory
    Then staging succeeds while artifact factory creation reports a construction error

  Scenario: Component registration resolves seeded builds and preview assets
    Given the Studio boot module can wire in-memory store and artifact doubles
    When Studio is registered with memory doubles and reads a build and its preview file
    Then the build state and preview bytes are returned
