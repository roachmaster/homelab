Feature: Remote HTTPS front door enforces single-path header routing and mTLS alias confinement
  All remote HTTP operations enter POST /forge/v1/dispatch, validate
  canonical Forge-* headers before decoding business effects, derive caller
  identity strictly from mutual TLS, and confine IDE inspection to configured
  project aliases.

  Scenario: Non-POST methods and non-dispatch paths are rejected at transport ingress
    Given the remote HTTPS gateway can enforce path and method admission before body inspection
    When a client sends GET, PUT, PATCH, or DELETE to /forge/v1/dispatch or any request to another path
    Then unsupported methods receive 405 with Allow POST and unknown paths receive 404 with zero bridge calls

  Scenario: Duplicate, malformed, or expired Forge routing headers fail before handler lookup
    Given the wire projector can validate required Forge-* headers and request expiry timestamps
    When a request repeats Forge-Destination, combines comma-separated values, or arrives past Forge-Expires-Unix-Ms
    Then projection rejects the request immediately without choosing a header winner or invoking a task

  Scenario: Header destination and typed payload variant mismatch is refused with zero effects
    Given the shared bridge can check agreement between the canonical header destination and decoded command variant
    When a header naming node.info@1 carries an inspection payload or an ungranted destination
    Then the bridge denies the mismatch before acquiring any provider lease or executing a client

  Scenario: Verified mTLS leaf identity governs node.info@1 and ignores body identity claims
    Given the TLS adapter can map a verified peer certificate into a private VerifiedContext
    When an authenticated peer invokes node.info@1 while supplying a conflicting identity string inside JSON
    Then authorization evaluates only the mTLS-derived subject and returns the node report

  Scenario: Remote IDE inspection confines reads to explicitly configured server project aliases
    Given forge-agent can bind ide.inspect@1 to pre-opened rooted project aliases
    When an authorized peer requests an unknown alias, a raw filesystem path, or a symlink escaping the root
    Then inspection is denied with zero host filesystem traversal outside the configured alias root

  Scenario: Graceful shutdown rechecks admission after signal receipt
    Given the HTTPS host can close bridge admission when a termination signal arrives
    When a shutdown signal fires between socket accept and bridge dispatch
    Then the in-flight request rechecks admission and refuses new task execution cleanly
