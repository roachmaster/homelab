Feature: People and MCP clients enter through Cloudflare
  Source = People and MCP clients
  Destination = Cloudflare Access and Tunnel
  Direction = Unidirectional

  A caller initiates a portal session or an MCP request. Cloudflare Access
  establishes the identity used by both application paths.

  Scenario: An admitted caller gets an authenticated request context
    Given Cloudflare Access can authenticate callers for the requested application
    When a person or MCP client satisfies the access policy
    Then the request reaches the tunnel with the authenticated principal

  Scenario: An MCP token or OAuth grant does not establish ingress identity
    Given Cloudflare Access can require an admitted identity for either application
    When an MCP client presents only an MCP bearer token or OAuth grant
    Then access is denied before Forge receives the request
