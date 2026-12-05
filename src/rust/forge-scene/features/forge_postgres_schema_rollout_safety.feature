Feature: PostgreSQL schema migrations enforce expand-and-contract rollback safety
  Service upgrades on K3s coordinate SQL migrations with binary rollouts so
  failed activations can safely revert to the prior healthy binary unless an
  irreversible migration has been explicitly gated.

  Scenario: Backward-compatible additive migrations allow safe binary rollback on activation failure
    Given a release can declare an expand-phase PostgreSQL migration compatible with the currently running binary
    When the migration succeeds and the new service binary fails its readiness probe
    Then K3s keeps or restarts the prior healthy binary version against the expanded schema without SQL errors

  Scenario: Failed migration preflight halts rollout before mutating schema or pods
    Given the migration runner can execute transactional DDL preflight against staging or dry-run locks
    When a migration script fails validation, checksum verification, or lock acquisition timeout
    Then the transaction rolls back completely and no service deployment is updated

  Scenario: Contract-phase migrations refuse automatic downgrade to an incompatible binary
    Given Forge can record minimum compatible binary versions alongside applied schema migrations
    When an operator or failed rollout attempts to start an older binary incompatible with the current migration level
    Then Forge refuses the unsafe binary downgrade and requires a forward repair release

  Scenario: Concurrent service pods wait for the single migration leader before serving traffic
    Given PostgreSQL advisory locks can serialize migration execution across starting pods
    When multiple role pods start alongside a pending migration
    Then exactly one migration runner applies the DDL while peer pods hold readiness until the target schema version is committed
