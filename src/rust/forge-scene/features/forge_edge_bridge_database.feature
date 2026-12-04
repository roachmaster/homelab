Feature: Forge Bridge commits admitted work to PostgreSQL
  Source = Forge Bridge
  Destination = Private PostgreSQL
  Direction = Unidirectional

  The Bridge submits admitted work through the task store. The task and
  its dispatch event in the PostgreSQL event log commit in one transaction.

  Scenario: An authorized submission creates a durable task and dispatch event
    Given Forge Bridge can admit work submissions for a caller's role
    When a valid typed submission reaches the task store
    Then the caller receives a task ID after PostgreSQL commits the task and its dispatch event together

  Scenario: Repeating a submission returns the original task
    Given the task store can recognize an already accepted submission
    When Forge Bridge repeats the submission with the same request identity
    Then the result references the original task and exactly one dispatch event exists

  Scenario: A database rollback rejects the submission
    Given the task and dispatch event need one successful database transaction
    When PostgreSQL rejects the transaction
    Then Forge returns a submission failure before reporting acceptance
