Feature: The task event stream persists work in PostgreSQL
  Source = Task event stream
  Destination = Private PostgreSQL
  Direction = Unidirectional

  The event stream records task events and their ownership changes
  durably before exposing the committed state to consumers.

  Scenario: A committed event survives a process restart
    Given the task event stream can persist an event and its task identity in PostgreSQL
    When the write commits and the event stream process restarts
    Then the consumer sees the original event with its recorded state

  Scenario: A failed write prevents publication of an uncommitted event
    Given the event stream can distinguish a committed write from a failed write
    When PostgreSQL rejects the event transaction
    Then the submission reports a storage failure and consumers see only committed work
