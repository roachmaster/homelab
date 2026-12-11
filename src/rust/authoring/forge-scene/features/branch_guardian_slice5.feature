Feature: The rc and release guardians qualify promotions

  Scenario: Order 3 qualifies a main promotion for rc
    Given the rc guardian can verify a promoted main candidate
    When the candidate passes Order 3
    Then the guardian advances rc to the verified revision

  Scenario: Order 3 rejects a main promotion
    Given the rc guardian can verify a promoted main candidate
    When the candidate fails Order 3
    Then the guardian resets rc to its healthy anchor and files a defect and an excise notice

  Scenario: The main guardian excises a culprit at its tip
    Given the main guardian can excise a culprit commit named by an excise notice
    When the culprit is still the main tip
    Then the guardian restores the rc healthy tree and wakes workspaces

  Scenario: The release promoter qualifies an rc candidate
    Given the release promoter can verify a qualifying receipt for an rc candidate
    When the receipt matches the staged candidate
    Then the promoter advances release and emits the ready event

  Scenario: The release promoter refuses an unqualified candidate
    Given the release promoter can verify a qualifying receipt for an rc candidate
    When no qualifying receipt exists
    Then the promoter refuses the promotion
