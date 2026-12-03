Feature: Forge requires tested artifact evidence before release staging
  Scenario: A completed build without smoke evidence cannot stage an artifact
    Given Forge can observe a successful release build whose binary matches its job and supplied checksum
    When the release publisher stages that binary without a passing smoke artifact manifest
    Then Forge refuses the request before copying the binary

  Scenario: Protected evidence qualifies the exact tested artifact
    Given Forge can observe a successful release build whose binary matches its job and supplied checksum
    And the protected verifier can attest the exact runtime artifact and cleanup
    When the release publisher admits the candidate binary
    Then Forge publishes the verified binary and immutable release record together

  Scenario: Protected evidence for different bytes cannot authorize copying
    Given Forge can observe a successful release build whose binary matches its job and supplied checksum
    And the protected verifier can attest only a different artifact digest
    When the release publisher admits the candidate binary
    Then Forge refuses the request before copying the binary

  Scenario: A receipt written without verifier authority cannot authorize copying
    Given Forge can observe a successful release build whose binary matches its job and supplied checksum
    And the build user can write JSON without the verifier's authority
    When the release publisher admits the candidate binary
    Then Forge refuses the request before copying the binary
