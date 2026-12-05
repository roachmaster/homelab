Feature: Agent proxies synchronize with and publish lease-checked branches to the Git remote
  Source = Agent proxy microservices
  Destination = Git remote repository
  Direction = Bidirectional

  Each proxy fetches main and its assigned feature branch, rebases locally,
  and publishes verified feature tips with force-with-lease protection while
  never pushing directly to protected main.

  Scenario: Verified rebase publishes cleanly with force-with-lease protection
    Given an agent proxy can fetch remote refs and push only its assigned feature branch with lease checks
    When the rebased feature branch passes hermetic checks and the remote branch tip matches the fetched lease
    Then the Git remote accepts the updated feature branch tip and rejects any direct push to main

  Scenario: Concurrent remote advancement refuses the push without overwriting commits
    Given the Git remote can compare the proxy's expected lease ref against the current remote branch head
    When another commit lands on the remote feature branch before the proxy pushes
    Then the remote rejects the stale lease push and the proxy re-fetches before synchronizing again
