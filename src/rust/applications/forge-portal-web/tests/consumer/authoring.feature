Feature: Portal authoring is scoped to configured grants
  Scenario: A writable project
    Given the session can edit the workspace
    When the author saves a verified document
    Then the catalog advertises managed writes and the change can be undone

  Scenario: A read-only project
    Given the session can only inspect the workspace
    When the author saves a verified document
    Then the capability is absent and no remote write occurs

  Scenario: Studio is configured
    Given the host can relay Studio requests
    When the author visits Studio
    Then the Studio page and worker are available

  Scenario: Studio is unconfigured
    Given the host can only serve the IDE
    When the author visits Studio
    Then the Studio mount returns not found
