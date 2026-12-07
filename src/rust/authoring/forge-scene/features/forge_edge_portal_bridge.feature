Feature: Forge Portal submits typed commands to Forge Bridge
  Source = Forge Portal
  Destination = Forge Bridge
  Direction = Unidirectional

  The portal initiates a Forge request with the authenticated principal and
  returns the correlated result to the browser.

  Scenario: A portal action makes one Forge dispatch
    Given Forge Portal can convert a browser action into a typed Forge command
    When an authenticated user submits a database operation or a work request
    Then Forge Bridge receives exactly one command with the principal and request identity
    And the browser receives the correlated operation result

  Scenario: A portal request with an invalid payload is rejected
    Given Forge Portal can validate the inputs for a typed command
    When an authenticated user submits a malformed action payload
    Then the browser receives a validation error before dispatch begins
