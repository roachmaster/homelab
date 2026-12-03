Feature: Cloudflare delivers admitted traffic to the Mission Control connector
  Source = Cloudflare Access and Tunnel
  Destination = Cloudflare tunnel connector
  Direction = Unidirectional

  Application requests move inward over the tunnel established by the
  Mission Control connector. The tunnel carries responses for those requests.

  Scenario: An admitted request arrives at its configured origin
    Given the connector can maintain the configured outbound tunnel
    When Cloudflare accepts a request for a declared application
    Then the connector receives the request with its authenticated identity and origin selection

  Scenario: A disconnected connector leaves the application unavailable
    Given Cloudflare can identify the connector assigned to the application
    When the connector loses its tunnel session
    Then the caller receives an unavailable result for the declared origin
