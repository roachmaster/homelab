Feature: Forge Bridge admits typed database operations to the internal manager
  Source = Forge Bridge
  Destination = PostgreSQL manager API
  Direction = Unidirectional

  Forge checks the authenticated caller and uses the command metadata to
  select the database operation. The internal manager receives the admitted
  operation and returns a correlated result.

  Scenario: A granted operation reaches the bound manager
    Given Forge Bridge can select a registered operation from typed command metadata
    And the caller can perform that operation under its assigned role
    When a portal or MCP database command passes admission
    Then the manager receives exactly one admitted operation for the declared resource
    And the request result identifies the operation that ran

  Scenario: The caller cannot select an elevated execution strategy
    Given Forge Bridge can enforce the registered operation and role requirements
    When a request claims an ungranted role or names an unsupported operation
    Then Forge rejects the request before the manager receives it
