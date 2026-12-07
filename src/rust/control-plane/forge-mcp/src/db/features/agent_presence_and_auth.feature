Feature: MCP enforces OAuth PKCE credentials and tracks bounded loopback agent presence
  Forge MCP authenticates external readers and agents with OAuth 2.1 PKCE
  or scoped bearer tokens, and persists lightweight connection heartbeats
  in a bounded loopback SQLite store without implying worker readiness.

  Scenario: A valid heartbeat records live presence until the staleness window expires
    Given the MCP presence store can record authenticated client heartbeats in a mode-0600 SQLite table
    When an administrator-mapped client sends a heartbeat every 60 seconds and then stops for 181 seconds
    Then the client shows as present during the active window and transitions to stale after 180 seconds
    And recording presence never advertises task-execution readiness or writes to PostgreSQL

  Scenario: Presence enforces the sixteen-agent cap and one-megabyte storage bound
    Given the MCP presence store can cap retained rows at 16 agents and 256 SQLite pages
    When 17 distinct agent identities attempt to record presence or exceed the page budget
    Then the store evicts the oldest stale entry or refuses unbounded growth within the 1 MiB ceiling
    And the database file is opened with symlink-refusal and close-on-exec flags

  Scenario: Loopback presence queries reject proxied or cross-origin headers
    Given the internal agent-presence endpoint can inspect socket origin and HTTP headers
    When a request arrives carrying CF-Connecting-IP, an Origin header, or duplicate Host headers
    Then the endpoint rejects the request before reading the SQLite presence table

  Scenario: OAuth code exchange requires a matching S256 PKCE verifier
    Given the MCP OAuth service can verify PKCE S256 code challenges against issued authorization codes
    When a client exchanges an authorization code with a wrong verifier or plain downgrade method
    Then token issuance is denied and the authorization code cannot be reused

  Scenario: Expired or revoked static bearer tokens fail before tool dispatch
    Given the MCP authenticator can validate static bearer tokens and their active grants
    When a caller presents an expired, revoked, or unknown bearer token
    Then the gateway returns unauthorized with zero database or runner calls

  Scenario: Subject identity stays isolated across concurrent token and OAuth sessions
    Given the MCP gateway can bind each verified token or OAuth grant to one canonical principal
    When two callers invoke MCP tools concurrently under different principals
    Then each request executes strictly under its own subject scope and idempotency namespace
