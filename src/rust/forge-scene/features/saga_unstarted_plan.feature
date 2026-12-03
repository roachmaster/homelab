Feature: A Plan that never launched resumes only from its attested workspace

  Scenario: A stopped Plan resumes from the recorded pristine workspace
    Given the operator can resume the fresh Plan after a failure before launch
    When the verified materialization evidence is submitted
    Then the same Plan requeues from the attested pristine workspace

  Scenario: Exact replay returns the durable resume receipt
    Given the operator can resume the fresh Plan after a failure before launch
    When the resumed Plan request is repeated with "the original key"
    Then the saved resume receipt returns with no new effects

  Scenario: A different key cannot resume the same stopped attempt again
    Given the operator can resume the fresh Plan after a failure before launch
    When the resumed Plan request is repeated with "a changed key"
    Then the Plan resume is rejected with status "409" and code "idempotency_conflict" without effects

  Scenario: The stopped Plan revision must match the request
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "a stale task revision"
    Then the Plan resume is rejected with status "409" and code "not_unstarted_plan" without effects

  Scenario: The Plan must be linked to its original continuation
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "no original continuation action"
    Then the Plan resume is rejected with status "409" and code "source_changed" without effects

  Scenario: A Plan with prior attempts cannot use first launch recovery
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "a second historical attempt"
    Then the Plan resume is rejected with status "409" and code "reconcile_required" without effects

  Scenario: A published attempt cannot be treated as unstarted
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "a published result"
    Then the Plan resume is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The stopped unit must match the attempt
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "a changed stopped unit"
    Then the Plan resume is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The rebuild must be attested
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "no materialization marker"
    Then the Plan resume is rejected with status "409" and code "materialization_not_attested" without effects

  Scenario: Ambiguous materialization evidence prevents resume
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "two materialization markers"
    Then the Plan resume is rejected with status "409" and code "materialization_not_attested" without effects

  Scenario: Workspace identity must match the reconciliation receipt
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "a different materialized workspace"
    Then the Plan resume is rejected with status "409" and code "materialization_not_attested" without effects

  Scenario: Only the scoped operator can attest materialization
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "a marker from the worker"
    Then the Plan resume is rejected with status "409" and code "materialization_not_attested" without effects

  Scenario: A stopped attempt with output chunks is not unstarted
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "result chunks from the stopped attempt"
    Then the Plan resume is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Other runtime checkpoints prevent unstarted recovery
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "an earlier runtime checkpoint"
    Then the Plan resume is rejected with status "409" and code "reconcile_required" without effects

  Scenario: A pinned recipe differing from the workflow cannot resume
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "a changed pinned recipe"
    Then the Plan resume is rejected with status "409" and code "source_changed" without effects

  Scenario: An open retry event blocks the startup retry
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "unresolved retry evidence"
    Then the Plan resume is rejected with status "409" and code "retry_exhausted" without effects

  Scenario: An unowned branch cannot resume native planning
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "an unowned branch"
    Then the Plan resume is rejected with status "409" and code "branch_not_qualified" without effects

  Scenario: Readiness failure rolls back provisional workflow reactivation
    Given the operator can resume the fresh Plan after a failure before launch
    When the operator submits the request with "missing reviewer readiness"
    Then the Plan resume is rejected with status "503" and code "unavailable" without effects
