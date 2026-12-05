Feature: Node-local runtime staging verifies artifacts into pod emptyDir before role launch
  Covers Diagram 6 (current node-local artifact path): runtime-release-stage
  populates the node release directory from protected build and smoke
  receipts, mounts it read-only via hostPath, and verifies bytes in an init
  container before launching FORGE_ROLE from pod-local emptyDir.

  Scenario: Protected build and smoke receipts stage an immutable node release directory
    Given forge-k8s can validate protected build digests and passing smoke evidence
    When runtime-release-stage runs for a verified runtime build output
    Then the binary and manifest are written atomically into a versioned node release directory
    And incomplete or unverified build outputs are refused before touching the node release root

  Scenario: Init container copies and verifies the staged binary into pod emptyDir
    Given a K3s runtime pod can mount the node release directory as a read-only hostPath volume
    When the pod starts its init container for a declared FORGE_ROLE
    Then the init container copies the binary into pod-local emptyDir and verifies its SHA-256 digest
    And the shared base image launches FORGE_ROLE from emptyDir with root filesystem writes disabled

  Scenario: Digest mismatch in init container fails pod startup closed
    Given the init container can compare the hostPath binary bytes against the expected manifest digest
    When the staged file on the node is missing, truncated, or altered
    Then the init container exits non-zero and the FORGE_ROLE main container never starts

  Scenario: Runtime containers cannot mutate the hostPath release directory
    Given the runtime chart can enforce read-only volume mounts and non-root security contexts
    When a running role process attempts to write or unlink inside the mounted hostPath directory
    Then the kernel denies the write and staged node artifacts remain intact

  Scenario: Node release pruning retains active and rollback versions while freeing disk space
    Given forge-k8s can inspect active Helm releases before pruning old node release directories
    When node release cleanup runs under a retention limit
    Then currently mounted and last-known-good rollback directories are preserved while older unreferenced stages are removed
