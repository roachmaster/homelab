Feature: Branch Guardian Slice 3 agent self-push and GitHub ingress

  Scenario: Verified writer self-push updates the agent branch and lands branch.published in the kernel outbox
    Given a workspace writer can publish verified agent commits against a local bare remote
    When the writer executes a receipt-gated publish for agy
    Then the bare remote advances refs/heads/feature/agy to the verified candidate commit
    And one branch.published guardian wakeup is delivered from the kernel outbox

  Scenario: Unverified writer publish without a receipt leaves the bare remote untouched
    Given a workspace writer can publish verified agent commits against a local bare remote
    When the writer attempts a publish without a verified receipt
    Then the publish order is refused and the remote feature ref stays unchanged

  Scenario: Cross-agent and upper-branch publish attempts fail locally before any network call
    Given a workspace writer can enforce compiled-in per-agent refspec scoping
    When the agy writer attempts to publish to refs/heads/feature/codex or refs/heads/main
    Then the push is refused locally with zero Git subprocess executions

  Scenario: GitHub observer ETag polling respects 304 and deduplicates 200 ref updates with internal publishes
    Given a GitHub observer can poll refs with ETag headers and emit HMAC-signed front-door ingests
    When an internal agy publish is followed by a 200 ETag poll and a 304 ETag poll
    Then the 304 poll emits zero dispatches and the kernel outbox holds only deduplicated wakeups

  Scenario: Unsigned or wrong-HMAC observer emissions are rejected before touching the kernel store
    Given the git.github.event.ingest front door can verify X-Hub-Signature-256 HMAC signatures
    When an unsigned emission and a wrong-HMAC emission arrive for refs/heads/main
    Then both emissions are rejected and zero kernel outbox records are created
