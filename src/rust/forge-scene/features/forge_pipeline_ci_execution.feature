Feature: The native verifier plans the required Forge CI gates
  The first executable scenarios exercise the branch and main policy
  selected by the production verifier.

  Scenario: Branch CI requires executable line coverage above 85 percent
    Given Forge can plan verification for an assigned feature branch
    When Forge constructs the native branch gate plan
    Then the gate requires a coverage stage with an exclusive threshold of 85 percent

  Scenario: Main CI requires K3s smoke evidence alongside the existing suites
    Given Forge can plan verification for main
    When Forge constructs the native main gate plan
    Then the gate requires Playwright, QA harness, and PostgreSQL verification
    And the gate requires a K3s candidate smoke stage

  Scenario: Main CI does not request unconditional full-workspace compilation
    Given Forge can plan verification for main
    When Forge constructs the native main gate plan without a declared root change
    Then compilation awaits an affected-crate selection and no unconditional workspace compilation is scheduled
