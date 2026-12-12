Feature: Host firewall reconciler keeps the declared forge_k3s table

  Scenario: Counter-only ruleset differences stay converged
    Given the host firewall reconciler can read the declared forge_k3s policy
    And nftables can report that table with counters and handles
    When the reconciler compares the live ruleset with the declaration
    Then the table stays in place and no ruleset is written

  Scenario: Drift from the declared table is corrected in one transaction
    Given the host firewall reconciler can read the declared forge_k3s policy
    And nftables can report a forge_k3s table that dropped the declared accept
    When the reconciler compares the live ruleset with the declaration
    Then one nft transaction installs the whole declared table

  Scenario: A candidate that would cut off management access is refused
    Given the host firewall reconciler can read a policy that would reject management access
    When the reconciler validates the candidate table
    Then apply is refused with a self-lockout error and nft is not invoked

  Scenario: Stale shadow tables are removed without touching k3s tables
    Given the host firewall reconciler can read the declared forge_k3s policy
    And nftables can report shadow tables beside kube-proxy and flannel tables
    When the reconciler compares the live ruleset with the declaration
    Then the shadow tables are deleted and the kube-proxy and flannel tables stay

  Scenario: Base chain priority change deletes and recreates the declared table atomically
    Given the host firewall reconciler can read the declared forge_k3s policy
    And nftables can report a live forge_k3s table whose input chain has priority -5
    When the reconciler compares the live ruleset with the declaration
    Then the transaction deletes the old table before defining the declared table
