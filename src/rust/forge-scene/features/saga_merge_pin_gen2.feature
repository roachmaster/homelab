Feature: Generation two audited pin refresh and plan-first merge orchestration sagas
  Audited pin refreshes run in an isolated worktree and replace stale pins one
  for one while refusing a second refresh in the same generation, and plan-first
  merge orchestration preserves manual human edits under reconciliation signals,
  regenerates generated assets without hand-merging, and exits with a decision
  payload on semantic conflicts without mutating the repository.

  Scenario: Pin refresh replaces stale pins once per generation and refuses a second refresh
    Given the saga harness can assemble repo tools and Jenkins memory doubles over the shared store
    And a queued task can carry stale base revision and policy digest pins at generation zero
    When pin refresh runs once with a passing gate and the caller records the audit event on the shared store
    And a second pin refresh is attempted in the same generation
    Then the task carries the new base revision and policy digest once without duplicated pin entries
    And the audit checkpoint event is recorded under the task correlation id with verified gate evidence
    And the second refresh is refused with generation limit exceeded and zero extra git mutations

  Scenario: Manual change conflict with Jenkins reconciliation signal preserves the human edit and reconciles
    Given the saga harness can assemble repo tools and Jenkins memory doubles over the shared store
    And a pull can conflict with a manual human edit while Jenkins reports reconciliation needed
    When merge orchestrate runs with the explicit reconciliation signal
    Then the orchestration finishes in reconciled status with exit code zero
    And the manual human edit is preserved from the base branch without being overwritten

  Scenario: Generated asset conflict resolves by running the authoritative generator command
    Given the saga harness can assemble repo tools and Jenkins memory doubles over the shared store
    And a pull can conflict on a generated web asset file
    When merge orchestrate runs for the generated file conflict
    Then the orchestration completes with exit code zero by invoking the generator command
    And the regenerated asset is staged without any manual hand merge

  Scenario: Semantic conflict exits with a decision payload and zero mutating calls
    Given the saga harness can assemble repo tools and Jenkins memory doubles over the shared store
    And a pull can hit a shared semantic conflict on core logic
    When merge orchestrate runs for the semantic conflict
    Then the orchestration exits with needs decision status and exit code three
    And the decision payload names the semantic conflict with zero mutating commands executed
