Feature: Forge MCP executes scoped read-only queries against PostgreSQL
  Source = Forge MCP
  Destination = Private PostgreSQL
  Direction = Unidirectional

  Forge MCP reads compact task briefs, schema metadata, and bounded
  read-only SQL projections using its dedicated read-only database role.

  Scenario: Scoped task and SQL reads return projections without write authority
    Given Forge MCP can connect to Private PostgreSQL using the read-only homelab_mcp role
    When an authenticated reader requests a task brief or an ordered SELECT query
    Then PostgreSQL returns the scoped rows and refuses any table or sequence mutation

  Scenario: Unauthenticated or write-attempting queries fail before altering state
    Given Private PostgreSQL can enforce role grants and read-only transaction mode on MCP sessions
    When a session attempts a mutating statement or accesses an ungranted table
    Then PostgreSQL denies the statement and rolls back the read-only transaction cleanly
