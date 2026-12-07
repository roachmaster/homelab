Feature: Additional owner continuations preserve the source lineage and bound the manual ledger

  Scenario: A new stopped and independently reviewed source can receive another owner turn
    Given an escalated workflow can retain a new stopped source after an owner continuation
    When the owner continues the new reviewed source
    Then the new manual action links the original authorization without replenishing either allowance

  Scenario: An identical follow-up replay returns the saved action receipt
    Given an escalated workflow can retain a new stopped source after an owner continuation
    When the same follow-up request is sent twice
    Then the saved follow-up receipt is returned without creating another action

  Scenario: Missing replay evidence requires reconciliation
    Given an escalated workflow can retain a new stopped source after an owner continuation
    When the completed follow-up has lost its matching control receipt
    Then the follow-up is rejected with code "reconcile_required" and no committed effects

  Scenario: A broken historical source binding stops the next turn
    Given an escalated workflow can retain a new stopped source after an owner continuation
    When a historical review has lost its source hash
    Then the follow-up is rejected with code "reconcile_required" and no committed effects

  Scenario: The fresh review must retain its original verification result
    Given an escalated workflow can retain a new stopped source after an owner continuation
    When the fresh review finish receipt no longer matches verification
    Then the follow-up is rejected with code "result_mismatch" and no committed effects

  Scenario: The manual source ledger enforces its total action limit
    Given an escalated workflow can retain a new stopped source after an owner continuation
    When all 32 manual source turns are consumed before the next request
    Then the follow-up is rejected with code "not_reviewable" and no committed effects
