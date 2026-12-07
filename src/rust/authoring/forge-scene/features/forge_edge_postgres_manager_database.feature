Feature: The internal PostgreSQL manager executes scoped database work
  Source = PostgreSQL manager API
  Destination = Private PostgreSQL
  Direction = Unidirectional

  The manager initiates the database transaction inside K3s with the scoped
  role for the admitted operation. It returns the result of that transaction.

  Scenario: An admitted operation commits within its database scope
    Given the manager can execute bounded schema or row operations with its assigned database role
    When an admitted operation succeeds inside the permitted database scope
    Then PostgreSQL commits the change and the operation result identifies the affected resource

  Scenario: A failed database operation rolls back
    Given the manager can execute an operation as one PostgreSQL transaction
    When PostgreSQL denies the operation or a statement fails after the transaction starts
    Then PostgreSQL rolls back the transaction and Forge reports the failure

  Scenario: The database accepts connections from inside its private boundary
    Given Forge can keep the production database private to K3s
    When a LAN client attempts to connect directly to PostgreSQL
    Then the connection is denied before a database session starts
