Feature: Forge CI records release-ready delivery events in PostgreSQL
  Source = Forge CI and release pipeline
  Destination = Private PostgreSQL
  Direction = Unidirectional

  Forge CI records the release-ready event alongside the published version
  after it can read the complete bundle from the shared artifact PVC. The
  outbox relay delivers it to the JetStream release stream.

  Scenario: A published bundle makes its release notification durable
    Given Forge CI can verify the published artifacts for the declared service roles
    When the complete bundle and its manifest become available on the shared PVC
    Then PostgreSQL commits the published version and one release-ready event naming the artifacts for each role

  Scenario: Repeating release recording preserves one event for delivery
    Given Forge CI can correlate the release event with its published version
    When CI retries recording a version after an interrupted response
    Then the outbox retains one release-ready event for that version
