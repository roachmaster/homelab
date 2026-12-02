Feature: Forge CI announces a ready release on the task event stream
  Source = Forge CI and release pipeline
  Destination = Task event stream
  Direction = Unidirectional

  Forge CI emits a release-ready event after it can read the complete
  published bundle from the shared artifact PVC.

  Scenario: A published bundle produces one durable release notification
    Given Forge CI can verify the published artifacts for the declared service roles
    When the complete bundle and its manifest are available on the shared PVC
    Then the event stream holds one release-ready event naming the published version and the artifacts for each role

  Scenario: Repeating publication reconciles the ready event
    Given Forge CI can correlate the release-ready event with its published version
    When CI retries publication after an interrupted event acknowledgment
    Then consumers see one durable notification for the published release
