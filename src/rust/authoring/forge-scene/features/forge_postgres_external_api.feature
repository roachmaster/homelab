# Public PostgreSQL external delivery store and external transaction factory BDD.
# Bound by authoring/forge-scene/tests/bdd_forge_postgres_boot/external_api.rs.

Feature: External delivery store and external transaction factory enforce scoped database calls
  The PostgreSQL external delivery store and external workflow transaction factory
  expose typed public operations over injected session and transaction providers,
  binding exact owner-scoped SQL statements and preserving transaction boundaries.

  Scenario: Delivery claim returns a scoped typed lease
    Given the external delivery store can acquire a scripted session for owner "alice"
    And the delivery database can return a scoped lease for owner "alice" and worker "worker-alpha" on project "homelab"
    When worker "worker-alpha" claims the next delivery lease
    Then the claimed lease carries action "00000000-0000-4000-8000-000000000101" for project "homelab" at generation "3"
    And the delivery session commits "3" statements for operation "claim"

  Scenario: Delivery claim with no pending row returns no lease
    Given the external delivery store can acquire a scripted session for owner "alice"
    And the delivery database can return no row for owner "alice" and worker "worker-idle"
    When worker "worker-idle" claims the next delivery lease
    Then no delivery lease is returned
    And the delivery session commits "3" statements for operation "claim"

  Scenario: Stale delivery lease renewal fails with conflict and rolls back
    Given the external delivery store can acquire a scripted session for owner "alice"
    And the delivery database can reject renewal of action "00000000-0000-4000-8000-000000000101" generation "3" token "00000000-0000-4000-8000-000000000202" with stale state "P0009"
    When the worker renews lease action "00000000-0000-4000-8000-000000000101" generation "3" token "00000000-0000-4000-8000-000000000202"
    Then the delivery store rejects with status "409" and code "stale_delivery_lease"
    And the delivery session rolls back after "3" statements for operation "renew"

  Scenario: Delivery checkpoint records the result and returns the confirmed receipt
    Given the external delivery store can acquire a scripted session for owner "alice"
    And the delivery database can confirm checkpoint of action "00000000-0000-4000-8000-000000000101" generation "3" token "00000000-0000-4000-8000-000000000202" with status "delivered"
    When the worker checkpoints lease action "00000000-0000-4000-8000-000000000101" generation "3" token "00000000-0000-4000-8000-000000000202" with status "delivered"
    Then the confirmed checkpoint receipt reports status "delivered" and receipt "rcpt-42"
    And the delivery session commits "3" statements for operation "checkpoint"

  Scenario: Malformed delivery lease identity fails with zero database requests
    Given the external delivery store can acquire a scripted session for owner "alice"
    When the worker renews lease action "not-a-uuid" generation "3" token "00000000-0000-4000-8000-000000000202"
    Then the delivery store reports a local validation error
    And the delivery session provider receives zero database requests

  Scenario: Delivery session acquisition failure stops before starting a transaction
    Given the external delivery store can acquire a scripted session for owner "alice"
    And the delivery session provider can fail acquisition with unavailable reason "pool exhausted"
    When worker "worker-offline" claims the next delivery lease
    Then the delivery store reports unavailable failure "pool exhausted"
    And the delivery session provider records "1" failed acquisition and zero started transactions

  Scenario: Read-only external transaction observes enabled service scope
    Given the external transaction factory can acquire a scripted transaction for owner "alice"
    And the external database can report service scope "true" for owner "alice" project "homelab" profile "muse-db" active "true"
    When a read-only external transaction checks service scope for project "homelab" profile "muse-db" active "true"
    Then the external transaction observes owner "alice" and enabled scope "true"
    And the external transaction commits "4" statements for operation "scope_enabled"

  Scenario: Writable external transaction admits an enqueue request
    Given the external transaction factory can acquire a scripted transaction for owner "alice"
    And the external database can admit enqueue for owner "alice" project "homelab" task "00000000-0000-4000-8000-000000000303" returning assignment "00000000-0000-4000-8000-000000000404"
    When a writable external transaction enqueues project "homelab" task "00000000-0000-4000-8000-000000000303"
    Then the external transaction returns assignment "00000000-0000-4000-8000-000000000404"
    And the external transaction commits "3" statements for operation "enqueue"

  Scenario: Failed observed statement rolls back the external transaction
    Given the external transaction factory can acquire a scripted transaction for owner "alice"
    And the external database can admit enqueue_v2 for owner "alice" project "homelab" task "00000000-0000-4000-8000-000000000303" returning assignment "00000000-0000-4000-8000-000000000505" and fail context insert "context-body" digest "sha256-abc" with conflict "context write conflict"
    When a writable external transaction enqueues v2 project "homelab" task "00000000-0000-4000-8000-000000000303" and stores context "context-body" digest "sha256-abc"
    Then the external transaction fails with store conflict "context write conflict"
    And the external transaction rolls back after "4" statements for operation "enqueue_v2_and_insert_context"

  Scenario: External transaction acquisition failure prevents callback execution
    Given the external transaction factory can acquire a scripted transaction for owner "alice"
    And the external transaction client can fail acquisition with unavailable reason "transactions busy"
    When a read-only external transaction checks service scope for project "homelab" profile "muse-db" active "true"
    Then the external transaction fails with unavailable store message "transactions busy"
    And the external transaction callback never runs and "1" failed acquisition is recorded
