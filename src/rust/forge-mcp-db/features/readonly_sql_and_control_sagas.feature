Feature: MCP enforces read-only SQL guardrails and idempotent control mutations
  Read-only SQL tools prevent mutation, lock abuse, and cursor tampering,
  while task cancellation and review decisions preserve idempotency across
  uncertain runner receipts.

  Scenario: Mutating or administrative SQL statements are rejected before execution
    Given the read-only SQL gateway can parse and scope incoming queries to granted views and tables
    When a caller submits INSERT, UPDATE, DELETE, DDL, COPY, advisory lock, or sleep functions
    Then the gateway rejects the statement before execution and leaves PostgreSQL unchanged

  Scenario: Paginated SQL requires a deterministic query match for cursor continuation
    Given the read-only SQL gateway can issue signed or bound continuation cursors for ordered queries
    When a caller supplies a cursor from one SQL statement alongside a modified SQL query or page filter
    Then the gateway refuses the mismatched cursor before running a second query

  Scenario: Schema listing and table description hide ungranted schemas
    Given the metadata inspector can filter PostgreSQL catalog results by the database role's grants
    When a caller lists tables or describes a table outside the granted read scope
    Then ungranted objects are omitted or refused without leaking column definitions

  Scenario: An uncertain cancellation receipt can be retried safely under the same caller key
    Given the runner transport can drop the first cancellation response after recording the request
    When the granted caller retries task cancellation with the same subject-scoped idempotency key
    Then the retry returns the settled cancellation receipt without recording a duplicate cancel event

  Scenario: A review decision with a stale revision or missing grant is refused
    Given Forge MCP can check decision grants and forward expected task revisions
    When a caller without decision authority or with a superseded revision submits a plan verdict
    Then MCP reports forbidden or conflict and leaves the active workflow phase intact
