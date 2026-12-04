Feature: Forge serializes merges to main and tells agents when to sync
  Approval to merge means independent review and the branch gate have
  passed. The lock covers the merge and its post-merge verification while
  agents continue working on their own feature branches.

  Scenario: Approval to merge acquires the main lock and notifies the agents
    Given Forge can reserve one active merge to main for an approved pull request
    When a pull request becomes approved to merge, the lock is available, and no main recovery hold blocks its admission
    Then Forge records the lock owner and publishes a merge pending event to all other agent proxies
    And the notice tells the agents that their branches will need to sync after the merge completes

  Scenario: Another approved pull request waits its turn
    Given Forge can queue approved pull requests behind the active main merge
    When another pull request becomes approved while main is locked
    Then the second publication waits for its turn and only the lock owner can attempt the merge
    And agents can continue work on their own branches

  Scenario: Confirmed merge publishes the sync event and keeps main locked
    Given Forge can confirm the result of the active merge against main
    When the merge succeeds
    Then Forge durably records the merge receipt and a main updated event for all other agent proxies
    And Forge schedules the required main tests under the active lock
    And queued pull requests remain unable to merge while verification is pending

  Scenario: A passing main run records the release candidate before unlocking
    Given Forge can settle the active verification and record its release candidate together
    When every required main test passes for the active merged result
    Then Forge records the passing main receipt and the release candidate for the verified delta
    And the main lock is released only after those records are durable
    And the next eligible pull request can proceed while release promotion runs separately

  Scenario: Agents sync their branches before submitting the next candidate
    Given each agent proxy can update its assigned feature branch from main in its own workspace
    When the proxy receives a main updated event or reconnects after missing the notification
    Then the proxy fetches the current main and integrates its changes before the next merge submission
    And Forge refreshes any waiting candidate that was prepared against an older main and reruns the required gates
    And conflicts enter the automatic repair or agent handoff path under the same publication event

  Scenario: A failed merge releases the lock after its outcome is known
    Given Forge can reconcile an interrupted or unsuccessful merge attempt with the repository
    When the attempt fails or loses its merge lease
    Then Forge confirms whether the pull request merged before allowing another merge attempt
    And a confirmed merge produces the merge receipt and sync event exactly once and retains the lock for main verification
    And if the pull request did not merge Forge withdraws the pending notice, releases the lock, and follows the retry policy

  Scenario: Late results cannot release another publication's lock
    Given Forge can validate the active lock owner and its lease before accepting a publication result
    When a previous lock holder reports an outcome after the lock has been reassigned
    Then the late report cannot release the current lock or publish a second notification
