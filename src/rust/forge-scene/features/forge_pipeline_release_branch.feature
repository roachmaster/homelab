Feature: The release branch promotes the passing main delta to K3s
  A release candidate identifies a passing main result and the verified
  change from the current release branch to that result. The release branch
  advances along verified main history. All fixes enter through main.

  Scenario: A passing main result creates one candidate for the current release delta
    Given Forge can compare the current release branch with the verified main result
    When the complete main test matrix passes and the verification result is delivered more than once
    Then Forge records one release candidate with the release branch baseline, verified result, and passing test evidence
    And the candidate includes all unreleased changes covered by that evidence, including the repair when main was held

  Scenario: A failed main result leaves the release branch unchanged
    Given Forge can require a complete passing main receipt for release admission
    When main fails required tests or still lacks required evidence
    Then the attempt creates no promotable candidate
    And no release branch update or K3s deployment is started for that result

  Scenario: Release branch movement causes the candidate delta to be reconciled
    Given Forge can refresh a pending candidate against the current release branch
    When the release branch advances before promotion
    Then Forge recalculates the remaining delta within the same release event
    And promotion requires passing evidence for the resulting source
    And an already included delta completes without a duplicate deployment

  Scenario: A conflict-free release advances along verified main history
    Given Forge can check whether promotion preserves the release branch history
    When the current release branch is an ancestor of the passing main candidate
    Then Forge records a passing conflict check and advances the release branch directly to the candidate
    And the original main commits and their history are preserved
    And the passing main receipt supplies the test evidence without rerunning the test suites on the release branch

  Scenario: An unexpected release branch conflict enters recovery
    Given Forge can check promotion without rewriting release history
    When the candidate cannot be applied because the release branch diverged
    Then Forge records the conflict or divergence and keeps the release branch at its current state
    And the same release event enters bounded recovery without starting a K3s deployment

  Scenario: A verified release branch update triggers the release build
    Given Forge can advance the release branch with the passing candidate and retain its evidence
    When Forge confirms the release branch has been updated
    Then Forge queues one release build and publication to the global release PVC
    And the completed publication triggers K3s rollout through a release-ready event
    And repeated delivery of the same branch update does not queue a duplicate release build

  Scenario: The first verified candidate can create the release branch
    Given Forge can verify the absence of the release ref and has a complete passing main receipt
    When the first release promotion is delivered twice and the release ref is still absent
    Then Forge creates the release ref at tested main without rewriting existing history
    And the first publication includes the complete artifact bundle for that source
    And replay recognizes the confirmed ref and schedules only one release build

  Scenario: An ambiguous release creation is reconciled before retry
    Given Forge can re-observe the release ref after losing the result of its initial update
    When the repository reports that another promotion created the release ref
    Then Forge adopts the matching verified promotion or re-evaluates ancestry against the observed tip
    And Forge never overwrites a release ref whose current state is unknown
