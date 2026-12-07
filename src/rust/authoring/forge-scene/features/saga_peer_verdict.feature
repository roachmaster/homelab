Feature: Recover a stopped peer verdict
  Forge can recover a stopped code review from its saved target, verdict and
  stop proofs. A recovery keeps the historical source and reviewer records.

  Scenario: Replay the original decide action exactly once
    Given Forge can inspect a stopped peer verdict and its immutable source
    When the same recovery request arrives twice
    Then the original action is available with a single recovery receipt

  Scenario: Refuse a different identity after a replay
    Given Forge can inspect a stopped peer verdict and its immutable source
    When a repeated recovery changes the idempotency key
    Then the recovery is rejected with "409" and "idempotency_conflict"
    And the workflow rows and notification count are unchanged

  Scenario: Keep an incomplete saved replay available for reconciliation
    Given Forge can inspect a stopped peer verdict and its immutable source
    When a saved recovery receipt loses its completion evidence
    Then the recovery is rejected with "409" and "reconcile_required"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse a malformed recovery request
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "a malformed key"
    Then the recovery is rejected with "400" and "invalid_request"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse a stale implementation revision
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "a stale revision"
    Then the recovery is rejected with "409" and "not_reviewable"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse a reviewer without a stop receipt
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "a missing stop receipt"
    Then the recovery is rejected with "409" and "reconcile_required"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse a changed source plan identity
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "a different source plan"
    Then the recovery is rejected with "409" and "result_mismatch"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse unconfirmed cleanup
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "unconfirmed cleanup"
    Then the recovery is rejected with "409" and "not_reviewable"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse a decide action from a different review
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "an unrelated decide action"
    Then the recovery is rejected with "409" and "not_reviewable"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse a second replay in the same workflow
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "a spent replay allowance"
    Then the recovery is rejected with "409" and "not_reviewable"
    And the workflow rows and notification count are unchanged

  Scenario: Preserve the code revision budget
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "an exhausted code budget"
    Then the recovery is rejected with "409" and "not_reviewable"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse recovery while workflow work is active
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "a live workflow action"
    Then the recovery is rejected with "409" and "reconcile_required"
    And the workflow rows and notification count are unchanged

  Scenario: Roll back replay when the reviewer is unavailable
    Given Forge can inspect a stopped peer verdict and its immutable source
    When recovery encounters "an unavailable reviewer"
    Then the recovery is rejected with "503" and "unavailable"
    And the workflow rows and notification count are unchanged

  Scenario: Scan past refused candidates and replay admitted work
    Given Forge can inspect a stopped peer verdict and its immutable source
    When the recovery scan sees a refused candidate before an eligible one
    Then the original action is available with a single recovery receipt

  Scenario: Surface a recovery scan store failure
    Given Forge can inspect a stopped peer verdict and its immutable source
    When a scanned workflow has an unreadable pinned recipe
    Then the scan reports the missing recipe as a store failure
    And the workflow rows and notification count are unchanged

  Scenario: Correct an isolated context digest transcription defect
    Given Forge can inspect a stopped verdict with a context digest transcription defect
    When the same recovery request arrives twice
    Then a fresh reviewer is queued and the original verdict remains historical

  Scenario: Roll back correction when the reviewer is unavailable
    Given Forge can inspect a stopped verdict with a context digest transcription defect
    When recovery encounters "an unavailable reviewer"
    Then the recovery is rejected with "503" and "unavailable"
    And the workflow rows and notification count are unchanged

  Scenario: Refuse a correction of an earlier correction
    Given Forge can inspect a stopped verdict with a context digest transcription defect
    When recovery encounters "an already superseding review"
    Then the recovery is rejected with "409" and "not_reviewable"
    And the workflow rows and notification count are unchanged
