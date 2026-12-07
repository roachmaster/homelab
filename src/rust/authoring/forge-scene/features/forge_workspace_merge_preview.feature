Feature: A Git preview distinguishes branch conflicts from execution failure

  Scenario: A genuine conflict records the exact paths and input revisions
    Given the repository scanner can inspect a feature tip and a main tip that conflict
    When Forge scans their proposed merge
    Then the report preserves both revisions and the unique conflicted paths

  Scenario: An operational error supplies no conflict evidence
    Given the repository scanner can encounter a Git execution failure after finding a merge base
    When Forge scans their proposed merge
    Then the scanner returns the execution error without a conflict report

  Scenario: A clean preview reports no paths to repair
    Given the repository scanner can inspect tips with compatible changes
    When Forge scans their proposed merge
    Then both revisions are retained in a clean report with no conflict entries
