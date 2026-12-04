Feature: Incomplete approval can return to the same independent reviewer

  Scenario: The owner corrects an incomplete approval for the same reviewer
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests the correction
    Then the same reviewer task is queued with the stored correction

  Scenario: A previous correction spends part of the same allowance
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction after one prior correction
    Then the prior correction consumes allowance in the current retry event

  Scenario: A stale command cannot queue a correction
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction with "a stale revision"
    Then the correction is rejected with status "409" and code "revision_conflict" without effects

  Scenario: An invalid key is rejected before searching for correction evidence
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction with "an invalid key"
    Then the correction is rejected with status "400" and code "invalid_request" without effects

  Scenario: Only the workflow reviewer can resume the review task
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction with "a wrong reviewer"
    Then the correction is rejected with status "409" and code "not_reviewable" without effects

  Scenario: The receipt must belong to the stopped reviewer attempt
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction with "a different receipt"
    Then the correction is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The stop proof must name the stopped reviewer unit
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "a different stop unit"
    Then the correction is rejected with status "409" and code "reconcile_required" without effects

  Scenario: The stop proof must be current when the review is escalated
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "proof older than the escalation"
    Then the correction is rejected with status "409" and code "reconcile_required" without effects

  Scenario: An active author attempt blocks the review correction
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "a live author attempt"
    Then the correction is rejected with status "409" and code "reconcile_required" without effects

  Scenario: An active publication blocks the review correction
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "an active publication"
    Then the correction is rejected with status "409" and code "reconcile_required" without effects

  Scenario: An escalation for a different reason cannot reopen a review
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "an unrelated historical escalation"
    Then the correction is rejected with status "409" and code "not_reviewable" without effects

  Scenario: The original decision must have handed off its review
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "no handoff evidence"
    Then the correction is rejected with status "409" and code "not_reviewable" without effects

  Scenario: The original approval must bind the approved plan artifact
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "a changed approved plan"
    Then the correction is rejected with status "409" and code "result_mismatch" without effects

  Scenario: The source verification must have confirmed cleanup
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "unconfirmed verification cleanup"
    Then the correction is rejected with status "409" and code "result_mismatch" without effects

  Scenario: Missing readiness rolls back workflow and review activation
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "no ready reviewer"
    Then the correction is rejected with status "503" and code "unavailable" without effects

  Scenario: The owner cannot reset the spent correction allowance
    Given the owner can correct a stopped reviewer with incomplete approval
    When the owner requests a correction while the evidence shows "a spent correction budget"
    Then the correction is rejected with status "409" and code "not_reviewable" without effects

  Scenario: The coordinator corrects incomplete approval under the original lease
    Given the coordinator can correct an incomplete approval under its decision lease
    When the coordinator requests a correction with "the current lease"
    Then the same reviewer task is queued with the stored correction

  Scenario: A lost decision lease prevents automatic correction
    Given the coordinator can correct an incomplete approval under its decision lease
    When the coordinator requests a correction with "an expired lease"
    Then the correction is rejected with status "409" and code "reconcile_required" without effects

  Scenario: Spent corrections trigger escalation from the automatic path
    Given the coordinator can correct an incomplete approval under its decision lease
    When the coordinator requests a correction with "a spent correction budget"
    Then the exhausted workflow hands off without queuing another reviewer attempt
