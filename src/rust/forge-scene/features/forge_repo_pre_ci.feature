# Pre-CI gate: diff-size splitting, focused test planning, and 4-point
# deployment contract checklist before expensive CI runs.
# Bindings: tests/bdd_forge_repo_pre_ci.rs.

Feature: Pre-CI gate catches contract errors and splits oversized diffs
  Before a full Jenkins or GitHub CI run starts, forge-repo evaluates diff size
  into area-scoped slices, plans focused crate tests, and checks deployment
  contract invariants so defects fail cheap and early.

  Scenario: Small diff and valid deployment checklist pass the pre-CI gate
    Given the pre-CI gate can read repository diffs and config files
    When a small diff with an HTTP 401 checklist and startup grace period runs through the gate
    Then the gate returns pass with focused crate commands

  Scenario: Oversized diff requires splitting into area-scoped review slices
    Given the pre-CI gate can partition diffs against a review budget
    When a forty-three file diff exceeds the single-review budget
    Then the gate returns split-required across separated area slices

  Scenario: Wrong HTTP status or zero grace period fails the deployment checklist
    Given the pre-CI gate needs valid deployment contract values
    When a checklist specifies HTTP 403 or zero-second startup grace without an entry bridge
    Then the checklist fails closed with explicit findings

  Scenario: Missing generated config file fails closed when existence check is enabled
    Given the pre-CI gate can verify the generated config file on disk
    When the target generated config path is absent from the filesystem
    Then the gate returns failed before running focused tests
