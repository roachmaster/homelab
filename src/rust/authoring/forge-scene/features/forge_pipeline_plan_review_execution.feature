Feature: The live plan reviewer admits only actionable revision requests
  Scenario: A vague objection cannot authorize a plan revision
    Given independent review can evaluate a plan against the task acceptance criteria
    When the reviewer submits a revise verdict with a finding that supplies no requirement or resolution condition
    Then the live review contract rejects the verdict before it can request another plan
