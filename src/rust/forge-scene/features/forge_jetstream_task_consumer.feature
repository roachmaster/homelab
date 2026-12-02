Feature: Forge acknowledges task delivery after PostgreSQL resolves ownership

  Scenario: A durable claim acknowledges the exact notification
    Given PostgreSQL can grant a lease for the notified task
    When an agent receives the eligible delivery
    Then the claim precedes acknowledgment for the same event and task
    And the agent receives the committed lease

  Scenario: A duplicate delivery can be acknowledged after durable resolution
    Given the task store can identify a notification whose work is already resolved
    When JetStream redelivers the completed notification
    Then Forge acknowledges the delivery and returns the recorded disposition without a lease

  Scenario: Temporary claim failures keep the notification available
    Given the task store can be unavailable and later defer ownership
    When Forge consumes the delivery during both temporary conditions
    Then neither attempt acknowledges the event and the delivery remains eligible for retry

  Scenario: A mismatched claim response cannot settle the notification
    Given the task store can return a response carrying a different task identity
    When Forge consumes the task notification
    Then the relay reports a claim contract failure and leaves the delivery unacknowledged

  Scenario: A missing broker acknowledgment preserves the committed lease
    Given the agent can acquire a lease while the broker acknowledgment is unavailable
    When the claim commits and acknowledging the delivery fails
    Then the agent receives its durable lease with the acknowledgment failure
