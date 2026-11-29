Feature: Pre-submit pin checks and read-only conflict classification sagas
  Deterministic read-only pin checks catch stale base revisions and stale
  policy digests before work submission ever reaches dispatch, and read-only
  conflict scans express manual changes as preserve and generated files as
  regenerate without mutating the repository.

  Scenario: A stale base revision is caught by pin check before submission without a 409 rejection
    Given the saga harness can assemble work admission and repo tools from boot memory doubles
    And main can advance past the task base revision before submission
    When pin check inspects the prepared submission pins against the live main ref
    Then the pin verdict is stale base with old and new revisions
    And zero submission dispatches occur and zero 409 rejections are recorded in the shared store

  Scenario: A stale policy digest is caught by pin check before submission without a 409 rejection
    Given the saga harness can assemble work admission and repo tools from boot memory doubles
    And the live workflow policy digest can rotate past the recipe digest before submission
    When pin check inspects the prepared submission pins against the live main ref
    Then the pin verdict is stale digest with old and new policy digests
    And zero submission dispatches occur and zero 409 rejections are recorded in the shared store

  Scenario: A pull encountering a manual edit classifies it as manual change to preserve
    Given the saga harness can assemble work admission and repo tools from boot memory doubles
    And a pull candidate can conflict with a manual human edit on main
    When conflict scan inspects the base and candidate pair
    Then the conflict context classifies the file as manual change with action preserve and human edit evidence
    And zero filesystem mutations occur during the read-only scan

  Scenario: A pull encountering a generated file conflict classifies it as generated to regenerate
    Given the saga harness can assemble work admission and repo tools from boot memory doubles
    And a pull candidate can conflict on a generated asset file
    When conflict scan inspects the base and candidate pair
    Then the conflict context classifies the file as generated with action regenerate never hand merge and generator evidence
    And zero filesystem mutations occur during the read-only scan
