Feature: Owner verification retries preserve the failed candidate and spent allowances

  Scenario: The owner requests a fresh verification on the stopped source
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the owner requests another verification
    Then one successor review is pending for the same stopped attempt at the next revision
    And the prior failure evidence and spent allowances are preserved

  Scenario: Replaying the verification request does not append a second successor
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification request is sent twice
    Then the original successor receipt is returned with no additional work

  Scenario: The completed verification request key cannot be reused for another intent
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification request changes under the completed key
    Then the verification request is rejected with status "409" and code "idempotency_conflict" with no committed effects

  Scenario: The retry must bind the current revision
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification fixture has "a stale revision"
    Then the verification request is rejected with status "409" and code "not_reviewable" with no committed effects

  Scenario: The retry must identify the latest failed review
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification fixture has "a mismatched failed review"
    Then the verification request is rejected with status "409" and code "not_reviewable" with no committed effects

  Scenario: An owner verification retry still consumes the infrastructure allowance
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification fixture has "an exhausted verification allowance"
    Then the verification request is rejected with status "409" and code "not_reviewable" with no committed effects

  Scenario: The stopped attempt must have positive process cleanup evidence
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification fixture has "an unconfirmed stop"
    Then the verification request is rejected with status "409" and code "reconcile_required" with no committed effects

  Scenario: The ancestry witness must match the historical verification result
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification fixture has "an altered ancestry witness"
    Then the verification request is rejected with status "409" and code "not_reviewable" with no committed effects

  Scenario: Unavailable reviewer readiness rolls back the checks phase
    Given the owner can request verification after the continued source stops at a witnessed ancestry prerequisite
    When the verification fixture has "no reviewer readiness"
    Then the verification request is rejected with status "503" and code "unavailable" with no committed effects
