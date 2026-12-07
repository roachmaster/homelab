Feature: Forge Cargo helpers, UI asset verification, and headless UI QA orchestration

  Scenario: Cargo helper parses quoted arguments safely and rejects exclusive feature flags
    Given a caller can invoke cargo helpers through an in-memory process executor
    When the caller runs the agent helper with quoted config arguments and checks exclusive features
    Then the executor receives literal tokenized arguments and exclusive feature flags are rejected

  Scenario: UI asset check rejects non-reproducible builds across two invocations
    Given a caller can supply two UI asset builds whose output files differ in SHA-256
    When the caller runs the UI asset reproducibility check
    Then the check reports a reproducibility failure before running browser checks

  Scenario: Headless UI QA succeeds across all four stages and records unchanged source consistency
    Given a caller can supply all QA prerequisites, stable git fingerprints, and a passing browser driver
    When the caller executes the headless UI QA orchestration
    Then the QA report marks all four stages passed with unchanged source consistency

  Scenario: Headless UI QA records driver deadline failure and never leaks subprocess logs
    Given a caller can supply a browser driver that exceeds its deadline after graceful cleanup
    When the caller executes the headless UI QA orchestration under a deadline timeout
    Then the QA report fails at browser-journeys with the driver_deadline category

  Scenario: Headless UI QA fails closed when repository source changes mid-run
    Given a caller can supply a repository whose file bytes change between QA start and completion
    When the caller executes the headless UI QA orchestration against the mutating repository
    Then the QA report marks source consistency as changed and fails the run
