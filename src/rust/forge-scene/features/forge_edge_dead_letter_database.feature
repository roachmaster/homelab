Feature: The dead-letter queue records failed work in PostgreSQL
  Source = Dead-letter queue
  Destination = Private PostgreSQL
  Direction = Unidirectional

  A dead-letter write preserves the failed attempt under the original task
  and releases the active slot for other work.

  Scenario: Failure recording releases the active attempt atomically
    Given Forge can save a dead-letter record and release an attempt in one PostgreSQL transaction
    When an authorized dead-letter report commits
    Then the original task has its attempt history and evidence available for retry
    And the active queue slot is free for another eligible task

  Scenario: Repeating a committed report retains one record for the attempt
    Given PostgreSQL can identify a dead-letter record by its task and attempt
    When Forge repeats the same failure report after an interrupted acknowledgment
    Then exactly one durable failure record exists for that attempt
