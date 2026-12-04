Feature: Recover stopped code preparation
  Forge can open a successor check for the same stopped implementation after
  an eligible preparation failure or a newer trusted readiness receipt.

  Scenario: Retry linked-base preparation once inside the infrastructure budget
    Given Forge can inspect a stopped linked-base preparation
    When a coordinator repeats the preparation retry request
    Then one pending successor uses the next revision and infrastructure retry
    And the failed review and stopped attempt remain historical

  Scenario: Reject a retry whose original repair candidate changed
    Given Forge can inspect a stopped linked-base preparation
    When recovery encounters "a broken parent candidate"
    Then the operation is rejected with "409" and "result_mismatch"
    And the recovery leaves all rows and notifications unchanged

  Scenario: Reject a retry when a newer code review already exists
    Given Forge can inspect a stopped linked-base preparation
    When recovery encounters "a newer review"
    Then the operation is rejected with "409" and "not_reviewable"
    And the recovery leaves all rows and notifications unchanged

  Scenario: Roll back preparation retry without a ready reviewer
    Given Forge can inspect a stopped linked-base preparation
    When recovery encounters "an unavailable reviewer"
    Then the operation is rejected with "503" and "unavailable"
    And the recovery leaves all rows and notifications unchanged

  Scenario: Deliver unstarted checks after typed workspace contention
    Given Forge can inspect workspace contention with a later source readiness receipt
    When a coordinator repeats the source readiness request
    Then one pending successor uses the same revision and counters
    And the failed review and stopped attempt remain historical

  Scenario: Deliver unstarted checks after a historical workspace contention receipt
    Given Forge can inspect historical contention with a later source readiness receipt
    When a coordinator repeats the source readiness request
    Then one pending successor uses the same revision and counters
    And the failed review and stopped attempt remain historical

  Scenario: Refuse a receipt taken before the checks were handed off
    Given Forge can inspect workspace contention with a later source readiness receipt
    When recovery encounters "an older reconciliation receipt"
    Then the operation is rejected with "409" and "reconcile_required"
    And the recovery leaves all rows and notifications unchanged

  Scenario: Refuse evidence from another workspace
    Given Forge can inspect workspace contention with a later source readiness receipt
    When recovery encounters "an unrelated workspace receipt"
    Then the operation is rejected with "409" and "reconcile_required"
    And the recovery leaves all rows and notifications unchanged

  Scenario: Refuse a failure with a different exception type
    Given Forge can inspect workspace contention with a later source readiness receipt
    When recovery encounters "a different failure class"
    Then the operation is rejected with "409" and "not_reviewable"
    And the recovery leaves all rows and notifications unchanged

  Scenario: Refuse a second readiness delivery anywhere in the workflow
    Given Forge can inspect workspace contention with a later source readiness receipt
    When recovery encounters "a spent delivery allowance"
    Then the operation is rejected with "409" and "not_reviewable"
    And the recovery leaves all rows and notifications unchanged

  Scenario: Roll back readiness delivery without a ready reviewer
    Given Forge can inspect workspace contention with a later source readiness receipt
    When recovery encounters "an unavailable reviewer"
    Then the operation is rejected with "503" and "unavailable"
    And the recovery leaves all rows and notifications unchanged
