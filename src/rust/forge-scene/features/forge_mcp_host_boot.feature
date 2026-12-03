# MCP host boot module registration, upstream binding check, and FakePort wiring.
# Bindings: tests/bdd_forge_mcp_host_boot.rs.

Feature: MCP host boot module enforces mission_control binding and assembles server
  The MCP host boot module validates URLs purely, requires forge.mcp.mission_control
  at freeze, and assembles Singleton McpServer instances cleanly.

  Scenario: Freezing MCP host without mission_control binding fails
    Given the MCP host boot group needs the mission control binding
    When MCP host is staged alone and frozen
    Then freeze fails because the mission control binding is absent

  Scenario: Component registration serves seeded work through the in-memory client
    Given the MCP host boot module can bind FakePort without network calls
    When MCP host is registered with an in-memory client and queries a seeded task
    Then the client returns the seeded task status
