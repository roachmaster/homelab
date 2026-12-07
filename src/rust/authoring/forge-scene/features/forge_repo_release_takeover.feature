# Release procedure and authorized takeover policy contracts:
# verifies dry-run rehearsal, 4-point deployment checklist enforcement,
# owner-only takeover lock against resume/double-apply, and Muse single-report waiting.
# Bindings: tests/bdd_forge_repo_release_takeover.rs.

Feature: Release procedure and authorized takeover enforce delivery safety
  Release rehearsal validates all four deployment checklist invariants before
  any side effect, and owner takeover records an immutable freeze preventing
  automated resume or double-apply while Muse reports a stall only once.

  Scenario: Release dry-run rehearsal records merge, cleanup, and restarts without side effects
    Given a release checkpoint can pass all deployment contract checks
    When release rehearsal executes in dry-run mode
    Then zero subprocesses run and the durable report lists all three restarts

  Scenario: Release procedure rejects HTTP 403 or zero grace period before any mutation
    Given a release checkpoint needs valid HTTP status and startup grace values
    When release validation checks a payload expecting HTTP 403 or zero grace
    Then validation fails closed with zero subprocesses spawned

  Scenario: Owner takeover records actor and freezes workflow against double-apply
    Given a workflow checkpoint can record an owner takeover event
    When the owner applies a takeover record and an automation resume runs afterward
    Then the owner takeover succeeds and any later resume attempt is refused

  Scenario: External agent takeover is refused and Muse reports a stall only once
    Given an external agent needs authorization rules while waiting on a stopped workflow
    When an external agent submits a takeover and Muse evaluates consecutive wait ticks
    Then external takeover fails and Muse emits only a single stall notice
