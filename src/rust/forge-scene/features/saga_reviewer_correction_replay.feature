Feature: Reviewer correction replays only a matching durable request

  Scenario: Historical digest receipts still replay
    Given the owner needs to recover a previously queued reviewer correction
    When the recorded request is replayed with "a legacy control receipt"
    Then the original correction receipt is returned without duplicate effects

  Scenario: An altered finish receipt cannot be replayed
    Given the owner needs to recover a previously queued reviewer correction
    When the recorded request is replayed with "a different finish receipt"
    Then the replay is rejected with code "reconcile_required" without effects

  Scenario: A different control digest cannot be replayed
    Given the owner needs to recover a previously queued reviewer correction
    When the recorded request is replayed with "an invalid control digest"
    Then the replay is rejected with code "reconcile_required" without effects

  Scenario: A missing control receipt requires reconciliation
    Given the owner needs to recover a previously queued reviewer correction
    When the recorded request is replayed with "a missing control receipt"
    Then the replay is rejected with code "reconcile_required" without effects

  Scenario: A changed owner note conflicts with the stored request
    Given the owner needs to recover a previously queued reviewer correction
    When the recorded request is replayed with "a conflicting request note"
    Then the replay is rejected with code "idempotency_conflict" without effects

  Scenario: Exact replay accepts the current stored resume digest
    Given the owner needs to recover a previously queued reviewer correction
    When the identical recorded request is sent again
    Then the original correction receipt is returned without duplicate effects
