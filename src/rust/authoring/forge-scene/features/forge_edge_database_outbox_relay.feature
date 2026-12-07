Feature: The Forge outbox relay reads committed delivery events from PostgreSQL
  Source = Private PostgreSQL
  Destination = Forge outbox relay
  Direction = Bidirectional

  The task event log supplies durable dispatch events. The relay marks
  each event published in PostgreSQL after JetStream acknowledges it.

  Scenario: Pending events survive a relay restart
    Given PostgreSQL can retain committed events and their publication state
    When the relay restarts before publication is confirmed
    Then the relay can recover the same pending events with their original identities

  Scenario: An event committed later remains eligible for publication
    Given the relay can track publication by event identity
    When concurrent database transactions become visible in a different order from event allocation
    Then every committed delivery event remains eligible until its own publication is confirmed

  Scenario: The relay records a confirmed publication against one event
    Given the relay can update the publication record for a specific committed event
    When JetStream acknowledges that event's publication
    Then PostgreSQL records that event as published and other pending events remain eligible
