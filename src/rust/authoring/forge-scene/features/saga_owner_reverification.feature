Feature: Owner reverification proves retained review lineage and preserves retry allowance

  Scenario: A Rust control receipt can prove the first verification retry
    Given the owner can retain a failed CI result after the first verification retry
    When the owner asks to verify the same stopped artifact again
    Then the linked review advances the manual count beyond the automatic allowance and preserves the failed evidence

  Scenario: An attributed historical receipt can prove the first verification retry
    Given the owner can retain a failed CI result after the first verification retry
    And historical verification receipts may carry the authenticated operator actor
    When the owner asks to verify the same stopped artifact again
    Then the linked review advances the manual count beyond the automatic allowance and preserves the failed evidence

  Scenario: Replaying the manual verification request returns its sole receipt
    Given the owner can retain a failed CI result after the first verification retry
    When the owner repeats the completed manual verification request
    Then the receipt replays without another review or notification

  Scenario: A different historical operator cannot establish ownership
    Given the owner can retain a failed CI result after the first verification retry
    When both historical receipts incorrectly claim another operator
    Then the source chain is rejected without creating any successor

  Scenario: Mismatched historical receipts cannot establish lineage
    Given the owner can retain a failed CI result after the first verification retry
    When the historical action receipt and control receipt disagree
    Then the source chain is rejected without creating any successor
