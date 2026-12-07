Feature: Forge repository AST graph, 1-hop affected planner, and dead-code analysis

  Scenario: Affected planner selects strictly one-hop direct dependents and skips transitive crates
    Given a caller can supply a three-crate chain graph where crate A is changed
    When the caller runs one-hop affected selection for build mode
    Then the affected plan includes crate A and crate B while skipping crate C

  Scenario: Affected planner refuses incomplete graphs and triggers portal UI conservatively
    Given a caller can supply an incomplete workspace graph with one changed file
    When the caller runs the affected planner over the incomplete graph
    Then the planner returns exit status 3 and marks portal UI as affected

  Scenario: Affected plan deferral check distinguishes incomplete graphs from global invalidation
    Given a caller can supply saved affected plans for both global invalidation and incomplete graphs
    When the caller verifies both saved plans for pull request deferral
    Then the deferral check requires full fallback for global invalidation and refuses the incomplete graph

  Scenario: Dead-code Rust AST layer reports advisory orphans and allow dead code census
    Given a caller can supply a workspace graph with an unreferenced file and a suppressed item
    When the caller analyzes the Rust AST dead-code layer
    Then the dead-code report lists both the advisory orphan file and the suppression entry

  Scenario: Dead-code Rust AST layer fails closed on incomplete graphs and unparsed files
    Given a caller can supply an incomplete workspace graph with an unparsed file
    When the caller analyzes the Rust AST dead-code layer
    Then the dead-code layer refuses to report a pass
