Feature: Forge declares durable NATS JetStream delivery on K3s
  Mission Control starts with one file-backed JetStream replica on a dedicated
  PVC. Forge applies Git-tracked declarations for the broker and its streams.
  The broker is an internal service with scoped service credentials.

  Scenario: A broker replacement reuses its volume and consumer state
    Given Forge can declare JetStream file storage on a persistent volume
    When K3s replaces the broker pod and reattaches its claim
    Then pending task notifications and durable consumer state are available after readiness

  Scenario: Private broker access is scoped to Forge service identities
    Given Forge can declare a private service and subject permissions for its clients
    When a caller lacks broker access or requests a subject outside its grant
    Then the broker denies the requested connection or operation

  Scenario: Task dispatch and release fan-out use distinct retention policies
    Given Forge can declare a JetStream work-queue stream and a bounded release stream
    When the outbox relay publishes a task dispatch and a release announcement
    Then eligible proxies share task delivery within the assigned pool
    And each intended service has independent release delivery progress

  Scenario: A full task stream preserves pending work in PostgreSQL
    Given Forge can configure the task stream to refuse new messages at its storage limit
    When a publish is rejected because the task stream is full
    Then the committed event remains pending for the outbox relay
    And agents draining the queue make capacity available for that publication
