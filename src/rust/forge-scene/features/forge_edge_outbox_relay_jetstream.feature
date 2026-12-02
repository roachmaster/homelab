Feature: The Forge outbox relay publishes committed events to NATS JetStream
  Source = Forge outbox relay
  Destination = NATS JetStream
  Direction = Unidirectional

  The relay selects the stream for the committed event type and uses a
  stable message identity. A JetStream publish acknowledgment confirms
  the PostgreSQL event's delivery record.

  Scenario: Publication is confirmed after JetStream stores the event
    Given the relay can request an acknowledged JetStream publication
    When it receives a successful publish acknowledgment for a committed event
    Then Forge records publication for that event ID

  Scenario: An unavailable or full stream preserves a pending event
    Given the relay can keep an event pending across a rejected or uncertain publication
    When JetStream refuses the publish or its acknowledgment is lost
    Then Forge retries the same publication identity after the configured backoff
    And the task remains durable in PostgreSQL throughout the outage
