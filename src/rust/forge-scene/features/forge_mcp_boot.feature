# MCP contract boot module and FakePort IoClient double.
# Bindings: tests/bdd_forge_mcp_boot.rs.

Feature: MCP contract boot module owns mission_control binding and FakePort
  The MCP contract boot module stages FakePort under forge.mcp.mission_control
  and executes typed MissionControlRequest queries without I/O.

  Scenario: Staging FakePort resolves seeded work tasks over IoClient
    Given the MCP contract boot module can stage FakePort under the mission control binding
    When FakePort is seeded with a task and queried through the frozen provider
    Then the provider returns the matching task view
