Feature: The connector delivers portal requests to Forge Portal
  Source = Cloudflare tunnel connector
  Destination = Forge Portal
  Direction = Unidirectional

  The portal origin receives browser requests and the identity established at
  Cloudflare Access. Responses return in the same browser exchange.

  Scenario: The portal accepts an admitted browser request
    Given the connector can select the configured portal origin
    When it receives a request for the portal from Cloudflare
    Then Forge Portal receives the browser request with its trusted caller context

  Scenario: The portal rejects an invalid ingress identity
    Given Forge Portal can verify the identity attached to an incoming request
    When the identity is missing, invalid, or meant for another application
    Then the browser receives an authentication failure before a portal session starts
