Feature: The Forge retry path returns eligible tasks to the event stream
  Source = Forge retry path
  Destination = Task event stream
  Direction = Unidirectional

  Retry submits a new eligible attempt under the original task ID. The
  task keeps its evidence, attempt history, and existing retry policy.

  Scenario: An eligible retry becomes claimable again
    Given Forge can schedule attempts using the recorded retry policy
    When the dead-lettered task becomes eligible for another attempt
    Then the original task is available for an eligible idle agent to claim
    And exactly one new attempt is scheduled

  Scenario: A task waits for an eligible retry after its current budget is spent
    Given Forge can retain failed work awaiting a later eligible retry
    When the current retry policy admits no attempt
    Then the task stays durably pending for retry and other eligible work can proceed
    And repeated evaluation preserves the recorded attempt budget
