Feature: Game asset cooker validates recipes, rasterizes sprites, and publishes atomically

  Scenario: Registrar rejects out-of-range atlas scale before any I/O
    Given the asset cook registrar can validate startup settings
    When a scale of 9 is staged for registration
    Then registration fails and zero ports are called

  Scenario: Recipe parser rejects duplicate JSON keys and part parent cycles
    Given the asset cook engine can validate authored sprite recipes
    When a recipe containing a part parent cycle is parsed
    Then recipe validation fails with a cycle diagnostic

  Scenario: Sprite exporter rasterizes rotated and mirrored poses cleanly
    Given the asset cook engine can rasterize pixel recipes in memory
    When a sprite sheet is exported for the final stage
    Then a valid RGBA PNG sheet and version-1 manifest are produced

  Scenario: Level validator enforces open patrol segments and sorted tables
    Given the asset cook engine can validate authored v1 levels
    When a level places a wall inside a guard patrol range
    Then level validation rejects the blocked patrol segment

  Scenario: Full cook caches intact atlases and publishes a generation symlink
    Given the asset cook service can cook levels and illustrated atlases over memory doubles
    When cooking runs twice without clean on unchanged sources
    Then the second cook reuses the cached atlas and publishes a valid manifest
