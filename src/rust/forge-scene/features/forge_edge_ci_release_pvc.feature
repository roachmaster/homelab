Feature: Forge CI publishes complete releases to the shared artifact PVC
  Source = Forge CI and release pipeline
  Destination = Shared release artifact PVC
  Direction = Unidirectional

  After promotion advances the release branch, Forge builds the versioned
  binaries and assets and publishes them together with their manifest.

  Scenario: A confirmed release advance produces a complete published bundle
    Given Forge CI can build a release from the promoted passing main delta
    When the release branch advances and the release build succeeds
    Then the shared PVC exposes the complete versioned bundle and its verified manifest

  Scenario: A partial upload is ineligible for service staging
    Given Forge CI can stage a release separately from published bundles
    When the build fails or publishing stops before the bundle is complete
    Then the attempted version is unavailable for staging and the last ready release remains available
