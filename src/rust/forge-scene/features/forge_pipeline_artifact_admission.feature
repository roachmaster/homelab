Feature: Forge requires tested artifact evidence before release staging
  Scenario: A completed build without smoke evidence cannot stage an artifact
    Given Forge can observe a successful release build whose binary matches its job and supplied checksum
    When the release publisher stages that binary without a passing smoke artifact manifest
    Then Forge refuses the request before copying the binary
