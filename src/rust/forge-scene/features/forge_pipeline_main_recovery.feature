Feature: A failed main test holds the merge queue while Forge repairs main
  Forge repairs main with a follow-up change. The failed merge remains in
  history and its release stays ineligible for promotion.

  Scenario: A required main test failure opens a high-priority repair task and merge hold
    Given Forge can record an accepted main test failure, a merge hold, and a repair request durably
    When a required test fails after a confirmed merge
    Then Forge leaves the merged changes in main and records the failed test with its evidence
    And the existing main lock enters recovery without opening ordinary merge admission
    And exactly one high-priority repair task for the active failure is made available to eligible agents
    And redelivery of the failure does not create a duplicate repair task

  Scenario: The hold pauses queued merges while agents continue feature work
    Given Forge can keep waiting pull requests in their existing queue order during a main recovery hold
    When queued or newly approved pull requests are ready while the hold is active
    Then ordinary pull requests stay queued and cannot acquire permission to merge
    And agents can keep committing and pushing to their assigned feature branches and running branch CI

  Scenario: Waiting pull request owners are told to expect a branch sync
    Given Forge can publish durable recovery notices to the owners of waiting pull requests
    When the recovery hold starts or a pull request joins the held queue
    Then Forge tells the waiting owners that their place is preserved and they must sync after the repair merges

  Scenario: A verified repair can merge while the queue is held
    Given Forge can admit a reviewed repair pull request linked to the active main failure
    When the repair passes the branch gate and the previously failing tests on the candidate integrated with current main
    Then only the linked repair can use the held main merge lock
    And ordinary pull requests remain queued until post-merge verification confirms recovery

  Scenario: A confirmed repair merge triggers branch sync while main is being verified
    Given Forge can persist a main updated event that agent proxies can recover after reconnecting
    When the repair merge is confirmed while the recovery hold is still active
    Then Forge notifies waiting owners that the repair is in main and their pull requests need a sync
    And each proxy fetches current main and integrates it into its assigned feature branch
    And Forge refreshes the waiting candidate and schedules the required checks under the same event without changing its queue position

  Scenario: A passing main run after the repair resumes the merge queue
    Given Forge can associate a verification result with the current recovery and repaired main
    When all required main checks pass after the repair merges
    Then Forge records main as healthy and creates a release candidate for the passing delta before lifting the recovery hold
    And each waiting pull request is eligible to resume in queue order once its branch includes the repair and its required checks pass

  Scenario: An unsuccessful repair cannot reopen the queue
    Given Forge can distinguish a valid recovery result from a failed or unrelated result
    When the repaired main still fails a required check or a passing result arrives for an older verification attempt
    Then the recovery hold stays active and the accepted evidence is retained
    And a confirmed failure of the repair schedules eligible high-priority follow-up work

  Scenario: Exhausted repair attempts preserve the failure and keep main held
    Given Forge can record exhausted repair attempts separately from the main recovery hold
    When a repair event exhausts its retry budget
    Then Forge records the failed attempt and its evidence in PostgreSQL for retry evaluation
    And the recovery hold retains the failure and repair history until a verified fix passes

  Scenario: An exhausted repair retries automatically when another approach is available
    Given Forge can evaluate alternate repair approaches and eligible agents within the active failure's recovery budget
    When a repair is dead-lettered and a materially different eligible approach remains
    Then Forge queues one high-priority attempt on the original repair event with the failure evidence and prior repair history
    And the attempt uses the alternate approach within the existing recovery budget while ordinary pull requests remain queued
    And repeating the failure notification leaves a single eligible repair attempt

  Scenario: A stalled recovery resumes when a new repair path becomes available
    Given Forge can retain a recovery hold separately from individual repair events
    When the recovery budget is exhausted or there is no eligible repair approach to schedule
    Then Forge records why recovery is stalled, preserves the hold, and leaves the active agent queue slot free
    And duplicate failure or capacity notices do not reset the exhausted budget
    And new evidence or newly eligible capacity can open one bounded follow-up under the same hold when it enables a different repair approach
