Feature: Forge records each outbox publication after its JetStream acknowledgment

  Scenario: The relay confirms admitted task and release events after publication
    Given the outbox can supply committed task and release events
    When the relay publishes the pending batch
    Then the broker receives a typed notification for each expected stream
    And each event is confirmed in PostgreSQL after its own acknowledgment

  Scenario: An uncertain publish is retried with the same message identity
    Given JetStream can accept a publication while its acknowledgment is lost
    When the relay restarts after the uncertain publish
    Then the event remains pending until an acknowledgment is received
    And the broker receives the same event identity on each delivery attempt

  Scenario: A refused publish leaves the durable event pending
    Given JetStream can refuse a committed event when its stream is full
    When the relay attempts publication during backpressure
    Then the event retains its pending status and the relay reports a publication failure

  Scenario: A full task stream allows independent release delivery
    Given JetStream can accept release events while the task stream is full
    When the relay attempts publication during backpressure
    Then the relay confirms the release and leaves both tasks pending
    And the relay reports the first task publication failure

  Scenario: An acknowledgment for another stream cannot confirm the event
    Given the publisher can return an acknowledgment for an unrelated stream
    When the relay receives the mismatched receipt
    Then the durable record stays pending with a contract failure

  Scenario: A malformed record cannot reach the broker
    Given the outbox can supply an event with an unsupported schema version
    When the relay reads that pending batch
    Then the relay reports a validation error before dispatch or confirmation

  Scenario: A later commit with a lower identity stays eligible
    Given different transactions can commit delivery records out of allocation order
    When the relay processes the earlier commit and later discovers the delayed record
    Then both records are individually confirmed under their original identities

  Scenario: Duplicate identity fields are rejected during notification decode
    Given a notification consumer can require one canonical event identity
    When a serialized notification repeats the event ID field
    Then the delivery envelope is rejected during validation

  Scenario: A duplicate outbox record stops the batch before publication
    Given the outbox can supply the same event twice in a pending batch
    When the relay reads that pending batch
    Then the relay rejects the batch and records no publication or confirmation

  Scenario: A zero broker sequence cannot confirm the event
    Given the publisher can acknowledge a stream without assigning a sequence
    When the relay receives the mismatched receipt
    Then the durable record stays pending with a contract failure

  Scenario: A failed confirmation leaves the event eligible for the next relay turn
    Given the outbox can fail to record a confirmation after publication
    When the relay retries after the failed store write
    Then the relay reports the store failure and eventually confirms both committed events
    And the already published event retains its identity on retry

  Scenario: A replacement relay recovers a release whose broker acknowledgment was not recorded
    Given the outbox can supply a committed release and lose its first confirmation write
    When a fresh relay reconciles that release after the store failure
    Then the relay publishes the same release identity again and records a single successful confirmation
