Feature: PostgreSQL resolves task event claims durably

  Scenario: A replay acknowledges an already resolved task
    Given PostgreSQL can recognize a previously resolved task event
    When the proxy consumes the task notification
    Then the claim transaction commits a resolved verdict for the exact event and task

  Scenario: A deferred task remains available for retry
    Given PostgreSQL can defer an eligible profile when work cannot be claimed
    When the proxy consumes the task notification
    Then the transaction commits a deferred verdict without a new lease

  Scenario: An invalid claim reply cannot acknowledge the delivery
    Given PostgreSQL can return an invalid claim disposition
    When the proxy consumes the task notification
    Then the invalid reply rolls back the transaction and returns a store error
