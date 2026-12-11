Feature: The main guardian qualifies branch publications

  Scenario: Order 2 qualifies a candidate
    Given the main guardian can verify a published feature candidate
    When the candidate passes Order 2
    Then the guardian promotes the verified revision and wakes workspaces

  Scenario: Order 2 rejects a candidate
    Given the main guardian can verify a published feature candidate
    When the candidate fails Order 2
    Then the guardian restores the healthy tree and files a defect
