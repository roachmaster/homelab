Feature: Main verification determines whether a merged commit can be released
  This acceptance specification describes the Forge pipeline after merge.
  Branch evidence and main evidence describe different test scopes.

  Scenario: A confirmed merge creates one verification request for the merged source
    Given Forge can durably record a merge and its post-merge verification request together
    When a confirmed merge is processed again after the coordinator restarts
    Then one main verification request exists for the actual merged commit and tree

  Scenario: A non-root change recompiles the affected crates and their dependents
    Given Forge can compare the merged source with main immediately before the merge and resolve the workspace dependency graph
    When the merge changes a non-root crate with both direct and indirect dependents
    Then the build plan recompiles the changed crate and every transitive dependent affected by it
    And unrelated crates stay out of the plan and compatible unchanged build outputs are reused
    And the receipt records the selected crates and why each was selected

  Scenario: A declared root crate change recompiles the workspace
    Given the main build policy can declare which foundational crates require a workspace rebuild
    When the merge changes a declared root crate
    Then the build plan selects the full Rust workspace and records the root crate that triggered it

  Scenario: A merge that affects no Rust build inputs skips recompilation
    Given Forge can distinguish Rust build inputs from documentation changes
    When a confirmed merge changes only documentation that is independent of the build
    Then the receipt records an empty crate rebuild set
    And the remaining required main verification stages continue

  Scenario: An incomplete dependency graph triggers recovery within the same event
    Given Forge can rebuild an incomplete dependency graph from the merged workspace
    When the affected crate set cannot be determined
    Then Forge retries build planning under the same verification event
    And an incomplete graph does not trigger a full workspace rebuild
    And Forge records exhausted planning attempts in the dead-letter queue for retry evaluation

  Scenario: Playwright journeys and their QA assertions run against the main candidate
    Given Forge can start the candidate portal and its browser fixture in an isolated environment
    When the main verifier runs the declared Playwright journeys and QA checks
    Then the report records executed journeys and their assertions for sign-in, session resume, and critical portal workflows
    And the receipt includes the browser and QA result with failure evidence when available

  Scenario: K3s smoke tests exercise the release candidate before promotion
    Given Forge can deploy the main candidate binaries and assets from the tracked role declarations into a disposable K3s environment
    When Forge runs the declared deployment smoke tests for that candidate
    Then the smoke report records startup, readiness, and an authenticated request to each declared role under test
    And the report records a test work event being written to PostgreSQL and processed by the agent proxy
    And the receipt records the tested bundle manifest, the reproducible release build inputs, and confirmed teardown

  Scenario: Main smoke exercises upgrades from the supported running versions
    Given Forge can reproduce supported service and PostgreSQL schema starting states in a disposable environment
    When main smoke rehearses the declared rollout using the candidate artifacts
    Then the rollout evidence covers the allowed mix of old and new service versions and preserves the work event path during each transition
    And a release with incompatible intermediate states fails smoke until a compatible sequence is declared

  Scenario: Missing required test evidence blocks release qualification
    Given Forge can validate the executed test counts and results for each required suite
    When a required suite is skipped, executes no tests, or reports only harness checks in place of browser execution
    Then Forge records which required evidence is missing and schedules eligible recovery
    And a successful command exit cannot qualify the candidate for release

  Scenario: A complete main run qualifies the merged source for release
    Given Forge can verify main against a declared matrix of required stages
    When the merged commit passes the required Playwright journeys, QA assertions, K3s smoke tests, PostgreSQL integration checks, and other declared service-backed suites
    And the run records confirmed cleanup
    Then the main receipt marks every required stage as passed and identifies the merged commit, tree, and verification policy
    And Forge records a release candidate covering that verified source before releasing the main lock

  Scenario: A required test failure blocks release after merge
    Given Forge can retain the merge receipt and the main verification verdict independently
    When a required Playwright, QA, smoke, or service-backed test fails on the merged commit
    Then Forge records the failed stage and preserves the completed merge receipt
    And release of that commit is blocked
    And Forge holds the merge queue and schedules a high-priority repair task

  Scenario: Unusable main evidence triggers a fresh verification attempt
    Given Forge can distinguish a failed required check from missing or stale evidence
    When a runner returns an incomplete receipt or a result for a different verification request
    Then Forge records why the result was unusable and preserves the existing merge receipt
    And Forge retries verification of the intended merged source under the same event
    And the main lock remains held while Forge recovers the result

  Scenario: A late result from a superseded attempt leaves the current run active
    Given Forge can associate verifier results with their individual attempts
    When a superseded attempt reports back while its replacement is running
    Then the late result is recorded with the earlier attempt for diagnosis
    And the current attempt continues under the same event

  Scenario: Exhausted verification recovery keeps main locked
    Given main verification recovery needs a bounded retry budget
    When recovery exhausts that budget without a usable verification result
    Then Forge records the verification attempt and evidence failure in the dead-letter queue for retry evaluation
    And ordinary merges stay paused and eligible verification recovery work is scheduled
