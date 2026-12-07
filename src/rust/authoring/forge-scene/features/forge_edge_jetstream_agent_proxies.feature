Feature: NATS JetStream delivers task notifications to agent proxies
  Source = NATS JetStream
  Destination = Agent proxy microservices
  Direction = Bidirectional

  JetStream delivers task notifications to a shared durable pull consumer
  for the eligible worker pool. A proxy pulls when it has capacity and
  acknowledges after a committed PostgreSQL claim or durable disposition.

  Scenario: An idle proxy acknowledges a task after its claim commits
    Given eligible proxies can share a durable pull consumer
    When an idle proxy receives a task notification and commits its claim
    Then the proxy acknowledges the delivery and starts the leased attempt

  Scenario: A delivery can be retried while PostgreSQL is unavailable
    Given JetStream can redeliver a notification lacking a committed disposition
    When an agent receives the notification during a database outage
    Then the notification remains eligible for redelivery after the outage
    And Forge preserves the task's retry budget until a work attempt runs

  Scenario: Transport redelivery preserves an existing task attempt
    Given a proxy can check the task and attempt in PostgreSQL before starting work
    When a duplicate notification arrives after a claim or completion has committed
    Then the delivery is acknowledged against the durable disposition and no duplicate attempt starts
