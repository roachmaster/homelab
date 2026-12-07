Feature: Independent review replacement preserves the source and original evidence

  Scenario: A context transcription error queues an independent replacement
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "a context digest transcription"
    Then a fresh independent review queues for the same source without approval

  Scenario: A code revision with known misplaced attestations queues a replacement
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "misplaced known revision attestations"
    Then a fresh independent review queues for the same source without approval

  Scenario: A plan revision with incomplete findings queues a new plan review
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "plan findings without actionable details"
    Then a fresh independent review queues for the same source without approval

  Scenario: A rehashed target cannot claim a different numeric source revision
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "a rehashed target with the wrong source revision"
    Then replacement is rejected with code "result_mismatch" without effects

  Scenario: A stale deciding lease cannot schedule a replacement
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "a stale deciding lease"
    Then replacement is rejected with code "reconcile_required" without effects

  Scenario: A reviewer attempt must supply a stop proof
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "a missing reviewer stop proof"
    Then replacement is rejected with code "reconcile_required" without effects

  Scenario: The reviewed source bytes must still match the signed target
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "changed trusted source bytes"
    Then replacement is rejected with code "result_mismatch" without effects

  Scenario: A source review with uncertain cleanup cannot be replaced
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "unconfirmed local cleanup"
    Then replacement is rejected with code "result_mismatch" without effects

  Scenario: Pending work in the same workflow blocks replacement
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "an unrelated pending action"
    Then replacement is rejected with code "reconcile_required" without effects

  Scenario: A later generation spends the allowance of the root review
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "an earlier review generation"
    Then the new review spends the allowance associated with the root review

  Scenario: A cyclic review history cannot spend another correction
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "a cyclic review generation"
    Then replacement is rejected with code "result_mismatch" without effects

  Scenario: An exhausted event escalates the workflow with no new review
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the coordinator processes "an exhausted reviewer correction event"
    Then the workflow escalates without queuing another replacement

  Scenario: The legacy sweep reopens a classified handoff once
    Given the coordinator can recover an escalated peer review with stored evidence
    When the legacy scan sees "a classified review"
    Then a fresh independent review queues for the same source without approval

  Scenario: A valid existing verdict requires no recovery
    Given the coordinator can recover an escalated peer review with stored evidence
    When the legacy scan sees "a valid verdict"
    Then the workflow is preserved without replacement

  Scenario: A schema without generation support leaves the handoff in place
    Given the coordinator can recover an escalated peer review with stored evidence
    When the legacy scan sees "an old schema"
    Then the workflow is preserved without replacement

  Scenario: The sweep requires retry events
    Given the coordinator can recover an escalated peer review with stored evidence
    When the legacy scan sees "disabled retry events"
    Then the workflow is preserved without replacement

  Scenario: Missing readiness rolls back a provisional reactivation
    Given the coordinator can recover an escalated peer review with stored evidence
    When the legacy scan sees "no ready reviewer"
    Then the workflow is preserved without replacement

  Scenario: Repeated processing returns the existing replacement receipt
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the same deciding action is repeated with "its original proof"
    Then the same replacement receipt returns without a duplicate

  Scenario: A mismatched saved target digest cannot replay
    Given the coordinator can replace an independent review with a recognized protocol defect
    When the same deciding action is repeated with "a corrupt saved action"
    Then replacement is rejected with code "result_mismatch" without effects
