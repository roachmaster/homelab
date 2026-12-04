Feature: Branch verification determines whether a reviewed change can merge
  This acceptance specification describes the Forge pipeline at the merge
  boundary. A passing run qualifies the reviewed candidate for merge. The
  publication event stays active when its candidate needs to be refreshed.

  Scenario: Each agent works on one persistent feature branch
    Given Forge can bind an agent identity to one assigned feature branch
    When the agent starts another task or a replacement worker takes over
    Then the worker uses the same assigned branch and an attempt to use another branch is rejected before checkout

  Scenario: Agents retain isolated workspaces and binary caches
    Given Forge can provision a dedicated Kubernetes persistent volume claim for each agent
    When two agents build concurrently and one worker pod is later replaced
    Then each worker mounts only its own agent's claim for the source checkout and compiled binary cache
    And the replacement worker reuses the matching cached binaries from that agent's claim

  Scenario: A binary cache miss does not stop branch verification
    Given Forge can build the candidate from source in the agent's workspace
    When the agent's cache is empty or has no compatible build outputs
    Then compilation rebuilds the required binaries on that agent's claim and the verification run continues

  Scenario: A reviewed candidate passes the branch gate
    Given Forge can verify the exact candidate from an agent's persistent feature branch
    And the candidate needs independent review approval before merge
    When the review approves that commit and Forge runs its required branch checks
    Then the receipt records formatting, imports and public re-exports, compilation, unit tests, component tests, and in-memory integration tests passing in that order
    And the receipt records zero compilation errors and zero unit and component test failures
    And the candidate's Rust workspace line coverage is recorded above 85 percent
    And the real-browser and external-service suites are recorded as not run
    And the candidate is eligible for merge

  Scenario: A failed branch stage stops the candidate
    Given Forge can record each required branch stage separately
    When the import or public re-export check fails
    Then the branch verdict is failed and identifies the failed stage
    And compilation and the remaining required stages are recorded as not run
    And the candidate stays blocked from merge

  Scenario: A compilation error blocks the merge
    Given Forge can distinguish a successful compile from a compilation error
    When formatting and import checks pass but compilation fails
    Then the receipt identifies the compilation error and records the downstream checks as not run
    And the candidate is ineligible for merge

  Scenario: A single unit or component test failure blocks the merge
    Given Forge can record individual failures from the required unit and component suites
    When either suite reports a failed test
    Then the receipt identifies the failing test and its suite
    And the branch gate fails even if every other executed test passes

  Scenario: Coverage must be strictly greater than 85 percent
    Given Forge can measure coverage across the workspace's own executable Rust source lines using the branch test suites
    When the required checks pass but coverage is exactly 85 percent or lower
    Then the receipt reports the measured coverage and the unmet threshold
    And the candidate is ineligible for merge

  Scenario: Missing coverage evidence causes automatic recovery
    Given Forge can distinguish valid candidate coverage from an incomplete report or a report from another attempt
    When the required checks pass but usable coverage evidence is unavailable
    Then Forge schedules a fresh coverage measurement within the same event before allowing the merge
    And exhausting recovery closes the attempt and frees the queue slot without waiting for the operator

  Scenario: Branch movement refreshes the candidate within the same event
    Given Forge can reconcile an active publication against its persistent feature branch and current main
    When either branch advances before the candidate merges
    Then Forge preserves the old attempt and refreshes the merge candidate under the same publication event
    And Forge schedules any review and verification required for the refreshed candidate automatically
    And the publication continues once the current candidate passes its gates

  Scenario: Forge repairs a mechanical merge conflict
    Given Forge can apply a deterministic repair for a generated file conflict
    When the candidate's merge hits that conflict
    Then Forge regenerates the file from its source and reruns the affected checks
    And the publication resumes under the original event without waiting for the operator

  Scenario: An agent resolves conflicts that need judgment
    Given Forge can assign a conflicted publication to an authorized agent
    When a conflict needs a source-level decision
    Then the agent receives the conflicting paths and repairs the candidate on the assigned feature branch
    And Forge schedules independent agent review and verification for the repaired candidate
    And the original event continues without asking the operator to resolve the conflict

  Scenario: Exhausted repair attempts release the queue slot
    Given publication recovery needs a bounded retry budget
    When automated repair and agent retries exhaust that budget without producing a mergeable candidate
    Then Forge records the original event, unresolved conflict, and attempted repairs in the dead-letter queue for retry evaluation
    And the next queued publication can proceed without operator input

  Scenario: An interrupted verifier run supplies no merge approval
    Given Forge can distinguish a passing run from one that is interrupted or incomplete
    When the verifier is cancelled, times out, or exits before all required evidence is recorded
    Then the run records the interruption or incomplete evidence
    And Forge schedules an eligible retry automatically or records the exhausted attempt in the dead-letter queue
