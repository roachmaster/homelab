Feature: Forge Source Agent inspection and source reads over a virtual disk

  Scenario: An authorized inspection reports the seeded project
    Given the source agent can inspect an authorized project on the virtual disk
    When the driver requests inspection of the granted project
    Then the report lists the seeded file and the disk records one listing and one read

  Scenario: An ungranted project cannot be inspected
    Given the source agent can inspect an authorized project on the virtual disk
    When the driver requests inspection of an ungranted project
    Then the agent denies the operation and the disk records no effects

  Scenario: A matching revision returns the exact source bytes
    Given the source agent can read the seeded file for the inspected revision
    When the driver requests the seeded file
    Then the document contains the inspected text and the disk records one bounded read

  Scenario: A changed file cannot satisfy the inspected revision
    Given the source agent can encounter changed bytes for an inspected file
    When the driver requests the seeded file
    Then the agent rejects the changed document after one bounded read

  Scenario: An ungranted project cannot be read
    Given the source agent can read the seeded file for the inspected revision
    When the driver requests source from an ungranted project
    Then the agent denies the operation and the disk records no effects

  Scenario: A source selection must identify a file
    Given the source agent can read the seeded file for the inspected revision
    When the driver submits a source selection without a file entry
    Then the agent rejects the selection before any disk operation

  Scenario: An expired source request cannot reach the disk
    Given the source agent can read the seeded file for the inspected revision
    When the driver submits the read with an expired deadline
    Then the agent reports expiry before any disk operation

  Scenario: A missing file surfaces as unavailable
    Given the source agent can encounter a missing file on the virtual disk
    When the driver requests the seeded file
    Then the agent reports unavailable after one bounded read

  Scenario: A file exceeding the read bound returns a limit failure
    Given the source agent can encounter a file that exceeds the disk read bound
    When the driver requests the seeded file
    Then the agent reports a limit failure after one bounded read

  Scenario: Binary bytes cannot become a source document
    Given the source agent can encounter binary bytes that match the inspected digest
    When the driver requests the seeded file
    Then the agent reports unavailable after one bounded read
