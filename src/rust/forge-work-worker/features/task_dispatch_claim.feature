Feature: An agent proxy settles a task notification using the PostgreSQL verdict

  Scenario: A replay acknowledges an already resolved task
    Given PostgreSQL can recognize a previously resolved task event
    When the proxy consumes the task notification
    Then the exact event and task are acknowledged after the claim transaction commits
    And the consumer returns no new lease

  Scenario: A deferred task remains available for retry
    Given PostgreSQL can defer an eligible profile when work cannot be claimed
    When the proxy consumes the task notification
    Then the deferred claim commits without an acknowledgment or a new lease

  Scenario: An invalid claim reply cannot acknowledge the delivery
    Given PostgreSQL can return an invalid claim disposition
    When the proxy consumes the task notification
    Then the claim transaction rolls back and the consumer returns an error without acknowledgment
