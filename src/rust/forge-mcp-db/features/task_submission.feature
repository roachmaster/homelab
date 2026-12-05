Feature: MCP admits the caller and returns the accepted task saga identity

  Scenario: A granted caller starts a planning task
    Given the authenticated caller can submit work for the selected project and profile
    When the caller requests the planning task through MCP
    Then MCP returns the queued task UUID and initial event sequence

  Scenario: An authenticated reader without a grant cannot submit
    Given the authenticated reader can access read tools but has no submission grant
    When the caller requests discovery and directly invokes the submission tool
    Then the tool is hidden and the direct request is rejected before runner I/O

  Scenario: An uncertain receipt can be retried under the same caller key
    Given the runner transport can lose the first receipt and return the second
    When the caller retries the same request after the transport error
    Then the caller sees an uncertain result followed by the queued task UUID
    And both requests use the same subject-scoped idempotency key

  Scenario: A runner conflict is returned without an accepted task
    Given the runner can report a conflict for the requested submission
    When the caller requests the planning task through MCP
    Then MCP reports the conflict without returning a queued receipt

  Scenario: An unrelated receipt cannot settle the request
    Given the runner can return a receipt with a different request identity
    When the caller requests the planning task through MCP
    Then MCP reports uncertainty and asks the caller to reuse its original key
