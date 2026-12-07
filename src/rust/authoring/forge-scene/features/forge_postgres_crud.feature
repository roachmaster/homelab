Feature: Configured PostgreSQL row CRUD
  Scenario: The reviewed policy soft deletes a row for its authorized owner
    Given the CRUD factory can use a scripted PostgreSQL client for an authorized owner
    When the owner requests deletion of a known label
    Then a scoped tombstone write is recorded and the deleted row identity is returned

  Scenario: An ungranted identity generates no database request
    Given the CRUD factory can use a scripted PostgreSQL client for an authorized owner
    When another identity requests deletion of the same label
    Then the operation is denied and the database client receives zero requests
