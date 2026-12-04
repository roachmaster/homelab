Feature: Plan review gives the planner one actionable list of required changes
  Forge evaluates the plan against the accepted task brief. Every required
  revision has a durable record, and the planner can propose another way to
  meet the same requirement.

  Scenario: The planner receives a clear brief before drafting
    Given Forge can prepare a task brief with the requested outcome, scope, constraints, and acceptance criteria
    When the planning event starts
    Then the planner and reviewer receive the same recorded brief
    And the brief distinguishes mandatory requirements from decisions the planner can make

  Scenario: The planner makes tradeoffs visible up front
    Given the planner can identify ambiguity and tradeoffs in the task brief
    When more than one approach satisfies the mandatory requirements
    Then the plan recommends an approach and records its assumptions and tradeoffs
    And the plan offers a feasible alternative for each tradeoff that materially affects acceptance

  Scenario: Review records all known blockers in one revision request
    Given the reviewer can assess the complete plan against the accepted brief
    When the reviewer finds several unmet requirements and some optional improvements
    Then Forge records one revision request containing all supported blockers found in that review
    And each blocker has a stable identifier, the affected requirement, supporting evidence, and an observable resolution condition
    And optional improvements are recorded separately and do not prevent approval

  Scenario: A revision must give the planner actionable work
    Given Forge can validate a review before issuing a revision request
    When a reviewer submits only a preference, a vague objection, or a duplicate blocker
    Then Forge preserves the submitted feedback for audit
    And the planner receives no new revision and spends no planning retry on that feedback
    And Forge returns incomplete review feedback for correction or reassignment

  Scenario: A compromise resolves a blocker by meeting the same requirement
    Given the planner can respond to each blocker with a correction or a concrete alternative
    When the planner submits an alternative with evidence that it meets the blocker resolution condition and preserves the mandatory requirements
    Then the reviewer can accept the alternative and record the reasoning against the original blocker
    And Forge approves the plan once every required blocker is resolved

  Scenario: Follow-up review stays focused on unresolved work
    Given Forge can track blocker history and what changed since the previous review
    When a reviewer assesses a revised plan
    Then unresolved objections retain their original identifiers and explain what is still missing
    And a new or reopened blocker requires an affected requirement and evidence from a new change or a newly discovered material risk
    And Forge preserves the prior resolution and records why any blocker was reopened

  Scenario: Repeated disagreement gets a bounded independent decision
    Given Forge can assign a disputed blocker to another authorized reviewer and enforce a review budget
    When the planner and reviewer disagree about whether a compromise meets the brief
    Then the independent reviewer receives the brief, blocker history, and proposed alternatives
    And the review decision records which acceptance condition the alternative satisfies or which requirement remains unmet
    And Forge records exhausted review attempts and the unresolved requirement in the dead-letter queue for retry evaluation
