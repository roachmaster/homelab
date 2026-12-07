# Asset-cook boot module normalization and FS/rasterizer memory doubles.
# Bindings: game/forge-asset-pipeline/tests/bdd_boot.rs.

Feature: Asset-cook boot module wires FS, rasterizer, and service factories cleanly
  The asset-cook boot module defers repository directory checks until factory
  creation and executes asset reads and rasterizer calls over memory doubles.

  Scenario: Registration defers repository directory checks until factory creation
    Given the asset-cook boot module can validate paths without touching disk
    When asset-cook is staged with a nonexistent repository directory
    Then staging succeeds while filesystem factory creation reports a construction error

  Scenario: Component registration serves seeded assets and rasterizer output in memory
    Given the asset-cook boot module can wire FS and rasterizer doubles
    When asset-cook is registered with memory doubles and reads a level and rasterizer reply
    Then the level bytes and rasterizer output are returned
