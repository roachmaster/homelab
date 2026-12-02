Feature: Forge Bridge submits admitted work to the task event stream
  Source = Forge Bridge
  Destination = Task event stream
  Direction = Unidirectional

  The Bridge submits an admitted work command and returns the durable task
  identity after acceptance.

  Scenario: An authorized submission creates claimable work
    Given Forge Bridge can admit work submissions for a caller's role
    When a valid typed submission reaches the task event stream
    Then the caller receives a task ID and the committed work is eligible for assignment

  Scenario: Repeating a submission returns the original task
    Given the task event stream can recognize an already accepted submission
    When Forge Bridge repeats the submission with the same request identity
    Then the result references the original task and exactly one work event exists
