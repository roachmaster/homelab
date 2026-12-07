# Wave 1C saga 1: standalone (non-IDE) web page over ui/ in-memory doubles.
# Specification only — no step bindings yet. A future binding assembles the
# page and dispatch doubles in memory; no IDE host, network, or database runs.

Feature: A standalone web page renders and completes a dispatch round-trip without the IDE
  A single non-IDE page renders from in-memory ui doubles and completes one
  POST /forge/v1/dispatch round-trip where the header destination and typed
  payload agree and the reply stays correlated with its request.

  Scenario: The standalone page renders seeded content without IDE surfaces
    Given the standalone web page can render its content from in-memory ui doubles
    And the page may open without an IDE session or editor surface
    When a visitor opens the standalone page address
    Then the seeded heading and primary action are visible on the page
    And no Agents, Workbench, Home, or Design IDE surface is visible

  Scenario: One primary action completes a correlated dispatch round-trip
    Given the standalone page can send one typed command to POST /forge/v1/dispatch
    And the in-memory dispatch double can record the header destination with its typed payload
    When a visitor activates the primary action once
    Then the dispatch double holds exactly one recorded request for the declared destination
    And the recorded destination and payload variant agree
    And the page shows the correlated reply outcome for that request
    And the recorded request id matches the displayed reply correlation

  Scenario: A mismatched payload is refused before any completed effect
    Given the dispatch double can check header and payload agreement before recording an effect
    And the standalone page can display a refusal without changing its settled content
    When a visitor submits a command whose payload variant disagrees with its header destination
    Then the page shows the refusal for the submitted request
    And the dispatch double holds no completed effect for the refused request
    And the previously displayed content remains unchanged on the page

  Scenario: A full visit completes in memory with zero external effects
    Given the standalone page needs only in-memory ui and dispatch doubles to complete a visit
    And the doubles may count every external call attempted during the visit
    When a visitor renders the page and completes one dispatch round-trip
    Then the visit completes with the reply visible on the page
    And the external call count stays at zero for network, database, and filesystem effects
