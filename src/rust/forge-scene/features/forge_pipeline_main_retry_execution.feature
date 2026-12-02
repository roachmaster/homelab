Feature: Main verification recovers unusable evidence within the active event
  Scenario: A result for another source triggers a fresh verification attempt
    Given the main verifier can receive an unrelated result and then confirm cleanup of the old attempt
    When Forge processes the result, confirms cleanup, and takes its next coordinator turn
    Then Forge obtains a second verification result for the intended source under the same event
