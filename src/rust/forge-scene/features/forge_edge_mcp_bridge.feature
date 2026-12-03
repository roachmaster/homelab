Feature: Forge MCP submits role-gated commands to Forge Bridge
  Source = Forge MCP
  Destination = Forge Bridge
  Direction = Unidirectional

  Forge MCP carries the verified principal into the same Bridge used by
  the portal. At the Forge REST boundary POST, PATCH, and DELETE select
  typed create, update, and delete commands.

  Scenario: Each authorized write request produces one typed command
    Given Forge MCP can translate an authenticated REST request into a typed command
    And the caller can perform the operation under the role assigned by Forge
    When the caller sends POST, PATCH, or DELETE for an admitted resource
    Then Forge records one Bridge dispatch carrying the corresponding create, update, or delete payload
    And the client receives the correlated outcome for its request

  Scenario: A caller without the required role receives a forbidden result
    Given Forge Bridge can evaluate the verified principal against the requested operation
    When an authenticated caller requests a write beyond its granted role
    Then the client receives a forbidden result before any database command begins
