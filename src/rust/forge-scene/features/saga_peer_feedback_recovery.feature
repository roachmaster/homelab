Feature: Peer feedback recovery binds distinct author source and reviewer verdict

  Scenario: A valid linked repair retains both artifact identities
    Given the child task can recover authenticated feedback from an independent revise verdict
    When the child requests peer recovery with "its distinct source and verdict digests"
    Then the child retains both identities and requeues only once

  Scenario: The workflow scanner recovers a stopped linked repair once
    Given the child task can recover authenticated feedback from an independent revise verdict
    When the peer recovery scan runs twice
    Then the child retains both identities and requeues only once

  Scenario: The independent reviewer artifact must still match the saved verdict
    Given the child task can recover authenticated feedback from an independent revise verdict
    When the child requests peer recovery with "a changed critic artifact"
    Then peer recovery reports a result mismatch without effects

  Scenario: The stored source digest must still match the published author result
    Given the child task can recover authenticated feedback from an independent revise verdict
    When the child requests peer recovery with "a changed stored source digest"
    Then peer recovery reports a result mismatch without effects

  Scenario: The parent review cannot substitute for the current child review
    Given the child task can recover authenticated feedback from an independent revise verdict
    When the child requests peer recovery with "the original parent review reused as current"
    Then peer recovery reports a result mismatch without effects

  Scenario: The original approved plan artifact must still match the reviewed plan
    Given the child task can recover authenticated feedback from an independent revise verdict
    When the child requests peer recovery with "a different approved plan artifact"
    Then peer recovery reports a result mismatch without effects
