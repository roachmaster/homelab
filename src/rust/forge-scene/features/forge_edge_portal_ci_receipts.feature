Feature: Forge Portal reads correlated verification receipts and stage logs
  Source = Forge Portal
  Destination = Protected CI receipts
  Direction = Unidirectional

  The portal projects immutable branch and main CI receipts alongside bounded
  stage log summaries for authenticated operators without mutating verifier state.

  Scenario: Operator opens correlated CI view from immutable verifier receipts
    Given Forge Portal can read protected CI receipts and lifecycle records by correlation identity
    When an authenticated operator inspects a branch or main verification run
    Then the portal displays the authoritative stage outcomes, coverage metrics, and bounded failure details

  Scenario: Portal read access cannot forge or alter a protected CI receipt
    Given Protected CI receipts can restrict write permissions exclusively to the Forge CI verifier
    When the portal service identity attempts to write or delete a receipt file
    Then storage access denies the mutation and existing verification evidence stays intact
