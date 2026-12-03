Feature: Agent proxies report failed attempts to the dead-letter queue
  Source = Agent proxy microservices
  Destination = Dead-letter queue
  Direction = Unidirectional

  A proxy reports an attempt that qualifies for dead-letter handling with
  its current work lease and the evidence needed by the retry path.

  Scenario: An eligible failure retains the information required for retry
    Given a proxy can report a failed attempt under its active lease
    When the attempt needs dead-letter handling under the stage policy
    Then the queue receives the original task ID, attempt identity, failure reason, and evidence references

  Scenario: A stale report cannot dead-letter an active replacement attempt
    Given the dead-letter queue can validate the active attempt ownership
    When a former owner reports a failure after a replacement takes the task
    Then the report is rejected and the replacement retains its lease
