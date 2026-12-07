# MCP DB boot module registration and in-memory SQL/task/auth/OAuth doubles.
# Bindings: tests/bdd_forge_mcp_db_boot.rs.

Feature: MCP DB boot module wires SQL, task read, token, and OAuth doubles
  The MCP DB boot module validates configuration purely, enforces optional
  PostgreSQL ordering at freeze, and executes over in-memory IoClient doubles.

  Scenario: Registration defers token file inspection until factory creation
    Given the MCP DB boot module can validate paths without touching disk
    When MCP DB is staged with a nonexistent token file path
    Then staging succeeds while auth factory creation reports a construction error

  Scenario: Component registration drives task read, SQL, token, and OAuth doubles
    Given the MCP DB boot module can bind in-memory backend, task, auth, and OAuth doubles
    When MCP DB is registered with memory doubles and all four providers execute
    Then every provider returns its seeded in-memory response
