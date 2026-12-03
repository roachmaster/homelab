Feature: Agent proxies submit feature verification to Forge CI
  Source = Agent proxy microservices
  Destination = Forge CI and release pipeline
  Direction = Unidirectional

  The proxy submits verification for work it owns. Forge CI returns a
  verdict and evidence for that attempt.

  Scenario: A passing feature attempt qualifies for merge review
    Given Forge CI can compile the feature and run its required unit and component tests
    When the proxy's candidate passes every required check with line coverage above 85 percent
    Then the proxy receives a passing verdict with evidence and the candidate can enter the reviewed merge workflow

  Scenario: Coverage at the threshold or a failed check blocks the candidate
    Given Forge CI can evaluate required checks and the strict line coverage threshold
    When a required check fails or line coverage is 85 percent or lower
    Then the proxy receives a failed verdict identifying the gate and the candidate stays in feature repair
