Feature: Forge Portal inspection and source reads in memory

  Scenario: An authorized project returns an inspection report
    Given the Portal can inspect a workspace with a seeded project report
    When the driver submits an inspection for the granted workspace
    Then the caller receives the projected report and the harness records one inspection

  Scenario: A project outside the catalog is denied
    Given the Portal can inspect a workspace with a seeded project report
    When the driver submits an inspection for an ungranted project
    Then the Portal denies the request before any harness operation

  Scenario: An unauthenticated caller cannot inspect even a granted project
    Given the Portal can inspect a workspace with a seeded project report
    When the driver submits the inspection without an authenticated session
    Then the Portal denies the request before any harness operation

  Scenario: A current inspected entry returns verified source
    Given the Portal can resolve an accepted report entry with seeded source
    When the driver requests the current inspected entry
    Then the caller receives the verified document and the harness records one selected read

  Scenario: A superseded report cannot authorize a read
    Given the Portal can resolve an accepted report entry with seeded source
    When the driver requests a source entry from a superseded report
    Then the Portal denies the request before any harness operation

  Scenario: An entry outside the report cannot authorize a read
    Given the Portal can resolve an accepted report entry with seeded source
    When the driver requests an entry outside the report
    Then the Portal denies the request before any harness operation

  Scenario: Corrupted upstream bytes do not become source
    Given the Portal can check seeded upstream bytes against the inspected digest
    When the driver requests the current inspected entry
    Then the caller receives an invalid response outcome without source text

  Scenario: An unavailable source port returns a typed failure
    Given the Portal can represent an unavailable source dependency
    When the driver requests the current inspected entry
    Then the caller receives an unavailable outcome without source text
