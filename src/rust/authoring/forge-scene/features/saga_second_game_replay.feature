# Wave 1C saga 2: minimal second 2D test game on game/ without Scout.
# Specification only — no step bindings yet. A future binding steps the
# engine and cooker in memory; no forge-game-scout import is permitted.

Feature: A second test game ticks, cooks, and replays on the shared engine without Scout
  A minimal 2D test game with its own entities and clip lengths steps at a
  fixed 60 Hz, cooks a manifest keyed by string IDs, and replays a recorded
  FGR1 session on the shared game/ engine with no Scout content.

  Scenario: Fixed 60 Hz stepping advances test entities deterministically
    Given the shared game engine can step a minimal test game at a fixed 60 Hz tick
    And the test game may define its own entities and clip lengths apart from Scout
    When the test game runs for 120 consecutive ticks with held movement input
    Then the engine reports exactly 120 completed ticks for the run
    And the test entity stands at the deterministic position for tick 120
    And the active clip shows the frame expected at tick 120

  Scenario: Cooking publishes a string-ID manifest for the test game
    Given the asset cooker can cook the test game into a manifest keyed by string IDs
    And each cooked entry may carry the test entity and clip identifiers as strings
    When cooking completes for the unchanged test game sources
    Then the published manifest lists each asset under its string identifier
    And every listed identifier resolves to cooked bytes in the manifest
    And no Scout identifier appears in the published manifest

  Scenario: FGR1 replay reproduces the recorded test session tick for tick
    Given the test game can record a bounded session in FGR1 form while it ticks
    And the replay reader can step a recorded FGR1 session on the shared engine
    When the recorded 120-tick session replays from its first tick
    Then replay finishes at exactly tick 120 with the recorded final position
    And the replayed clip frame matches the recorded frame at every checked tick
    And the replay outcome matches the live outcome without new cooked assets

  Scenario: The test game runs on game/ with no Scout dependency
    Given the shared engine in game/ can run a game from cooked bytes and tick inputs alone
    And the test harness may list every crate the running game depends on
    When the test game boots and completes its replay using only engine doubles
    Then the dependency list holds the shared engine and test doubles with no forge-game-scout entry
    And the running game shows only test entities with no Scout entity present
    And the completed replay holds no Scout clip identifier in its manifest
