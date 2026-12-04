Feature: The connector delivers authenticated client requests to Forge MCP
  Source = Cloudflare tunnel connector
  Destination = Forge MCP
  Direction = Unidirectional

  The MCP origin receives requests over the shared tunnel. Forge MCP uses
  the identity established by Cloudflare Access for request admission.

  Scenario: The MCP origin accepts the authenticated caller context
    Given the connector can select the configured MCP origin
    When an admitted MCP request arrives over the tunnel
    Then Forge MCP receives the request and its trusted principal

  Scenario: Forge MCP rejects a direct request with an untrusted identity
    Given Forge MCP can validate the ingress identity for its application
    When a client supplies a forged identity header or a standalone MCP credential
    Then the request is rejected before tool dispatch
