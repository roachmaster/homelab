Feature: JetStream consumers bound redelivery storms, poison messages, and outbox growth
  Durable pull consumers handle database outages with delayed negative
  acknowledgments, extend leases on slow claims, escalate poison deliveries
  at max_deliver, and bound PostgreSQL outbox retention after confirmation.

  Scenario: Database unavailability negatively acknowledges with backoff delay
    Given a JetStream pull consumer can issue delayed negative acknowledgments when PostgreSQL is unreachable
    When a proxy receives a task notification during a temporary PostgreSQL connection outage
    Then the consumer negatively acknowledges the delivery with a bounded backoff delay rather than tight-loop redelivering
    And the task's execution retry budget in PostgreSQL remains untouched

  Scenario: Slow claim resolution extends JetStream ack_wait with in-progress heartbeats
    Given a consumer can send JetStream in-progress advisories while awaiting a contended database lock
    When PostgreSQL claim resolution takes longer than half the consumer ack_wait window
    Then the consumer extends the broker delivery lease before ack_wait expires so another proxy cannot pull a duplicate

  Scenario: Exhausting max_deliver escalates a poison notification into durable inspection
    Given Forge can monitor JetStream max-deliver advisories alongside durable task state
    When a malformed or contract-failing delivery exhausts its max_deliver ceiling without acknowledgment
    Then the advisory handler records a durable dead-letter diagnostic and alert against the affected event
    And the task never remains silently stranded in queued state without visibility

  Scenario: Post-duplicate-window relay retries still settle idempotently at the consumer
    Given JetStream can assign a second sequence if the relay retries after the broker duplicate window elapses
    When a prolonged broker outage causes the relay to republish an event outside the deduplication window
    Then the proxy's PostgreSQL claim check recognizes the already resolved event identity and acknowledges both sequences cleanly

  Scenario: Confirmed outbox records are pruned after the retention horizon without losing audit history
    Given PostgreSQL can distinguish confirmed outbox rows past their retention horizon from pending publications
    When the outbox maintenance job runs
    Then old confirmed outbox rows are pruned in bounded batches while unconfirmed rows and coding_events history remain intact
