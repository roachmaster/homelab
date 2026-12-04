Feature: Forge presents correlated CI receipts and delivery progress

  Scenario: A failed branch receipt supplies the authoritative stage results
    Given Forge can read a branch receipt alongside related lifecycle and hosted observations
    When the operator opens the CI view for the correlation
    Then the view contains one branch run with the receipt outcome and lifecycle timestamps
    And the test stage combines its phases and preserves the recorded failure
    And the stages after the failure show as unrun

  Scenario: Large receipts retain totals and cap the displayed details
    Given Forge can read a receipt with more test cases and subphases than fit in the CI view
    When the operator opens the CI view for the correlation
    Then the view preserves aggregate counts and shows the first 64 cases and subphases

  Scenario: Completed main verification can coexist with an active portal release
    Given Forge can read a successful main verification and a deploying portal release
    When the operator opens the CI view for the correlation
    Then the verification stages show as passed and the portal release runs without a completed exit code

  Scenario: A busy correlation retains the most recent runs
    Given Forge can read ten completed verification records in reverse order
    When the operator opens the CI view for the correlation
    Then the view shows the newest eight runs in chronological order
