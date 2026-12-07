Feature: Forge repository architecture and syntax guards

  Scenario: Workspace import checker rejects unresolved and private imports
    Given a caller can supply an in-memory Rust crate with a broken import and a private item
    When the caller runs the workspace import checker
    Then the import report records an R1 unresolved error and an R2 visibility violation

  Scenario: Workspace import checker fails on syntax errors and feature-gated unreachable pub
    Given a caller can supply an in-memory crate with broken syntax and a feature-gated unreachable pub
    When the caller runs the workspace import checker
    Then the import report records an R0 parse failure and an R4 reachability warning

  Scenario: Core layer guard rejects forbidden upward layer dependencies
    Given a caller can supply an in-memory forge-core tree where provider imports task
    When the caller runs the core layer check
    Then the layer report rejects the forbidden provider to task edge

  Scenario: Process exec guard rejects unapproved raw Command spawns
    Given a caller can supply an in-memory crate containing a raw Command spawn outside allowlisted adapters
    When the caller runs the process exec guard
    Then the process exec report rejects the unapproved subprocess site

  Scenario: Process exec guard catches aliased spaced and post-test spawns and parse errors
    Given a caller can supply an in-memory crate with an aliased spawn after cfg test and a broken file
    When the caller runs the process exec guard
    Then the process exec report flags both the aliased spawn and the syntax error

  Scenario: Portal style check rejects duplicate YAML keys and CRLF line endings
    Given a caller can supply an in-memory portal YAML file with duplicate keys and CRLF endings
    When the caller runs the portal style check
    Then the style report flags both the duplicate key and the CRLF violation

  Scenario: Dependency guard rejects cyclic and leaked dependencies
    Given a caller can supply workspace metadata containing a core to forge-clients dependency
    When the caller validates the package dependency graph
    Then the dependency validator refuses the forbidden edge

  Scenario: Test summary guard rejects zero executed tests and ignored counts
    Given a caller can supply cargo test logs with zero executed or ignored cases
    When the caller runs the test summary guard
    Then the summary guard refuses silent skips while accepting clean runs
