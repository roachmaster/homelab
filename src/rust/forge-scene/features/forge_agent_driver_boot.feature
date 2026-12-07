# Agent-driver boot module registration and benchmark/command-policy doubles.
# Bindings: authoring/forge-agent/src/driver/tests/bdd_boot.rs.

Feature: Agent-driver boot module wires benchmark and command-policy doubles
  The agent-driver boot module validates paths without touching disk, defers
  token checks until factory creation, and executes over in-memory doubles.

  Scenario: Registration defers token file reads until factory creation
    Given the agent-driver boot module can validate paths without touching disk
    When the agent-driver is staged with a nonexistent token file
    Then staging succeeds while benchmark factory creation reports a construction error

  Scenario: Component registration loads fixture cases and validates commands in memory
    Given the agent-driver boot module can wire benchmark and command-policy doubles
    When the agent-driver is registered with memory doubles and runs a fixture lookup and command
    Then the seeded fixture and parsed command output are returned
