Feature: The Forge retry path reloads and reschedules dead-lettered work in PostgreSQL
  Source = Private PostgreSQL
  Destination = Forge retry path
  Direction = Bidirectional

  The retry worker reads the stored task, failure history, and retry
  state. It commits an eligible new attempt and its dispatch event
  together. The outbox relay publishes that committed event to JetStream.

  Scenario: A durable dead-letter record enters retry evaluation
    Given the retry worker can discover committed dead-letter records
    When a failed attempt has been recorded and the retry worker takes its next turn
    Then Forge evaluates the original task with its existing failure history and retry budget

  Scenario: Retry evaluation resumes after a restart
    Given PostgreSQL can retain pending retry state across worker replacement
    When the retry worker restarts after the dead-letter write commits
    Then it discovers the same task and resumes its recorded retry evaluation

  Scenario: An eligible retry records exactly one new dispatch
    Given Forge can schedule attempts using the recorded retry policy
    When the dead-lettered task becomes eligible for another attempt
    Then PostgreSQL holds one new eligible attempt and its dispatch event under the original task ID
    And the task can be offered to any eligible idle agent

  Scenario: A task waits for an eligible retry after its current budget is spent
    Given Forge can retain failed work awaiting a later eligible retry
    When the current retry policy admits no attempt
    Then the task stays durably pending for retry and other eligible work can proceed
    And repeated evaluation preserves the recorded attempt budget

  Scenario: A worker loss returns an expired lease to retry
    Given Forge can discover an expired lease even after the notification was acknowledged
    When the owning proxy disappears before completing the work
    Then the retry path evaluates the original task and fences the previous owner
