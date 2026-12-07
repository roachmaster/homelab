Feature: Agent workspaces converge on main after a confirmed merge
  PostgreSQL owns the desired revision, workspace lease, and repair state.
  JetStream wakes proxies so they can read the current PostgreSQL record.

  Scenario: A confirmed merge records desired state before waking the proxies
    Given Forge can confirm a merge and commit the desired revision for every assigned agent
    When Forge accepts the merge receipt and JetStream is unavailable
    Then every assigned agent has the merged revision recorded as its target
    And the same transaction records pending wakeups for later publication
    And a reconnecting proxy can discover its target from PostgreSQL before receiving a notification

  Scenario: A newer merge supersedes delayed and duplicate wakeups
    Given Forge can record successive confirmed merges in their accepted order
    When the newer merge commits and JetStream subsequently delivers the older wakeup twice
    Then the proxy reads and fetches the newer desired revision
    And the delayed deliveries neither regress the target nor create duplicate sync work
    And a successful result for the older revision leaves the newer sync pending

  Scenario: Feature work checkpoints before transferring workspace write authority
    Given a feature worker can hold the write lease for its assigned PVC
    When sync is requested while that worker has unsaved feature changes
    Then sync waits and leaves the checkout and its uncommitted changes intact
    And the worker checkpoints its changes before releasing the lease
    And only the sync lease holder can change the checkout after that release

  Scenario: Concurrent sync jobs and resumed feature work cannot share a writer lease
    Given competing proxies can request the same workspace lease
    When one proxy acquires the lease and a previous holder reports a late completion
    Then only the current holder has write authority for that PVC
    And the late report cannot complete sync or release the current lease
    And feature work can resume after the current holder releases the workspace

  Scenario: An expired lease cannot admit a second writer while the old pod can still write
    Given Forge can reconcile a lost workspace lease with the previous pod's termination evidence
    When the lease expires while the previous pod's status is unknown
    Then sync remains pending without mounting the checkout for writing
    And a replacement can take write authority after Forge confirms the old writer has stopped

  Scenario: A confirmed conflict creates one repair task for the branch owner
    Given Forge can classify a merge preview and record a repair for the assigned branch
    When the same conflict is reported twice for the same feature and main revisions
    Then exactly one repair task is assigned to the branch owner
    And the task records the conflicting paths and both input revisions
    And the checkout keeps its feature work and remains ineligible for delivery until repaired

  Scenario: An operational failure enters retry without waking an agent for repair
    Given Forge can distinguish a failed fetch or unavailable pod from a merge conflict
    When either operational failure interrupts a pending sync
    Then the failure is recorded and sync stays eligible for retry
    And no merge repair task is created and the desired revision is retained

  Scenario: A repair completion unblocks only the matching sync
    Given the branch owner can finish a repair under the workspace lease
    When Forge verifies the repaired checkout against the current desired revision
    Then the owner can proceed to the required branch verification without manual input

  Scenario: A repair for an older target leaves newer sync work pending
    Given Forge can receive a repaired checkout after the desired revision advances
    When verification confirms the checkout contains only the superseded target
    Then the newer sync remains pending and branch delivery stays held

  Scenario: A workspace conflict leaves main verification and other agents independent
    Given Forge can track branch delivery separately from protected main verification
    When one agent has a conflict while another agent syncs and the main gates run
    Then only the conflicted agent's next delivery is held by that repair
    And the other agent can continue feature work and branch verification
    And passing protected main tests qualify the release candidate even while repair is pending

  Scenario: Current agent workspaces cannot qualify a failed main release
    Given Forge can record current workspaces and a protected main verification failure
    When all assigned checkouts include the merged revision and a required main test fails
    Then the merged revision remains ineligible for release and deployment
