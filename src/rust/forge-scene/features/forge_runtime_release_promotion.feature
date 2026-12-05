Feature: Forge promotes verified main history and activates the assigned artifact claim

  Scenario: First promotion advances release and selects the declared PVC
    Given Forge can verify main and observe the intended bound role claim
    When the operator requests promotion and the remote release ref is absent
    Then the promoted revision and claim reach one guarded activation request

  Scenario: An unsuccessful main check rules out promotion
    Given the protected receipt can record a failed required check
    When the operator requests release promotion
    Then the receipt is rejected before Git, claim lookup, or activation

  Scenario: A replaced claim fails before release publication
    Given Forge can observe a role claim with a different UID
    When the operator requests release promotion
    Then Forge rejects the claim without moving release or applying Helm

  Scenario: Helm preflight failure prevents a branch update and activation
    Given the declared role can fail Helm preflight after release admission
    When the operator requests release promotion
    Then Forge reports the preflight failure without moving release or activating the role

  Scenario: A diverged release branch is preserved
    Given the existing release history can diverge from tested main
    When the operator requests release promotion
    Then Forge rejects the update without issuing any Helm request

  Scenario: Repeating a healthy promotion does not reactivate the role
    Given Forge can observe the exact promoted revision already healthy on the assigned claim
    When the operator repeats the promotion
    Then Forge reports the current deployment without a Git write or another activation

  Scenario: A missing push receipt is reconciled before activation
    Given Forge can observe the intended ref after an interrupted Git push
    When the operator requests release promotion
    Then Forge activates the confirmed revision after exactly one push

  Scenario: A claim replacement after a successful push stops activation
    Given Forge can observe a replacement claim after confirming the release ref
    When the operator requests release promotion
    Then the release branch stays advanced and Forge issues no activation request

  Scenario: A passing receipt for an obsolete main revision cannot promote
    Given Forge can verify a passing receipt while remote main points to a newer revision
    When the operator requests release promotion
    Then no build, claim lookup, Git write, or Helm request follows
