Feature: Forge MCP submits role-gated commands to Forge Bridge
  Source = Forge MCP
  Destination = Forge Bridge
  Direction = Unidirectional

  Forge MCP carries the verified principal into the same header-routed
  Bridge used by the portal. Every admitted write or control invocation
  enters POST /forge/v1/dispatch with a canonical Forge-Destination header
  and matching typed command payload.

  Scenario: Each authorized MCP mutation dispatches one header-routed typed command
    Given Forge MCP can project an authenticated tool call into a canonical Forge header and typed payload
    And the caller can perform the destination operation under the role granted by Forge
    When the caller invokes an admitted create, cancel, or decision tool
    Then Forge Bridge records one admitted dispatch where destination, contract version, and payload variant agree
    And the client receives the correlated outcome for its request

  Scenario: A caller without the required role or with a mismatched variant receives refusal before effects
    Given Forge Bridge can evaluate the verified principal and header-variant agreement before port execution
    When an authenticated caller requests an ungranted operation or supplies a mismatched payload variant
    Then the client receives a refusal before any database or runner command begins
