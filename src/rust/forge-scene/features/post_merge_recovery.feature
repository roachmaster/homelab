Feature: Main verification recovers only its frozen source
  Scenario: A pending main verification reuses its frozen request
    Given the main verifier can retain a queued observation
    When two coordinator turns observe the same action
    Then the exact frozen request reaches success with one preparation

  Scenario: A success for another tree requires cleanup
    Given the main verifier can return a success for a different tree
    When the coordinator observes that result
    Then the action stays pending and requires cancellation

  Scenario: A foreign owner cannot start verification
    Given the main coordinator can reject a foreign owner
    When the coordinator observes that action
    Then no transport, checkpoint, or finish occurs

  Scenario: An unsubmitted deadline expires without transport
    Given the main coordinator can see an expired unsubmitted action
    When the coordinator observes that action
    Then the action fails with no transport effect

  Scenario: A submitted deadline cancels its frozen queue
    Given the main verifier can retain a queued observation before expiry
    When a later turn observes the expired deadline
    Then cancellation finishes the action without another preparation or verification

  Scenario: An unrelated cancellation cannot establish stopped proof
    Given the main verifier can return an unrelated cancellation followed by exact cleanup
    When three coordinator turns observe the same action
    Then only the exact cleanup finishes the retained action
