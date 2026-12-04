Feature: The registered workspace proxy hands a conflict to the assigned repair writer

  Scenario: Feature ownership delays sync and one repair survives redelivery
    Given feature work can retain the assigned PVC while a main update is recorded
    When the owner checkpoints and the proxy later observes a conflict and duplicate wakeups
    Then sync starts only after release and the assigned repair keeps one task and writer identity
    And a competing proxy starts no second Job
    And verified repair allows the next feature writer

  Scenario: New main during repair leaves the writer bound to its original Job
    Given a proxy can have an active repair when a newer main revision is recorded
    When the original repair stops after proving its own target
    Then the next sync targets the newer revision and no duplicate repair starts

  Scenario: A proof for another Job cannot release the repair writer
    Given a repair result can name a different writer lease for the same target
    When the proxy observes the mismatched proof
    Then the proxy rejects the proof and keeps the feature writer blocked
