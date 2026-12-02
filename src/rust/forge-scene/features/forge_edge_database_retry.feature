Feature: The Forge retry path reads dead-lettered tasks from PostgreSQL
  Source = Private PostgreSQL
  Destination = Forge retry path
  Direction = Unidirectional

  The retry worker reads the stored task, its failure history, and the
  recorded retry state from PostgreSQL.

  Scenario: A durable dead-letter record enters retry evaluation
    Given the retry worker can discover committed dead-letter records
    When a failed attempt has been recorded and the retry worker takes its next turn
    Then Forge evaluates the original task with its existing failure history and retry budget

  Scenario: Retry evaluation resumes after a restart
    Given PostgreSQL can retain pending retry state across worker replacement
    When the retry worker restarts after the dead-letter write commits
    Then it discovers the same task and resumes its recorded retry evaluation
