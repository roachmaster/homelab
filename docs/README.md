# Forge documentation

Start with the [current implementation overview](design/implementation-status.md)
for the system and its delivery path. The [Rust workspace index](../src/rust/README.md)
and its ten workspace guides own package inventory, public APIs, dependency
direction and build commands.

## Browse

- [Test strategies](../README.md#test-strategies) covers unit tests and black-box in-memory component tests.

- [Architecture](architecture/README.md) covers contracts, workflow, verification and release.
- [Design](design/README.md) covers the Portal, Workbench and documentation tooling.
- [Operations](operations/forge-mac-node-macos26-bringup.md) records the macOS node bring-up.
- [Diagrams](diagrams/README.md) includes editable views and historical schematics.
- [Proposals](proposals/README.md) includes designs, implementation notes and retained PDFs.
- [Roadmap](roadmap/forge-framework.md) describes delivery priorities.
- [Reports](reports/README.md) and [repository reviews](reviews/README.md) retain dated evidence.
- [Mantra](MANTRA.md) describes the engineering principles behind Forge.

Deployment configuration lives with the [K3s charts](../src/resources/deploy/k8s/charts)
and [Mission Control resources](../src/resources/deploy/mission-control).
The [preserved task queue](../src/resources/deploy/mission-control/preserved-task-queue/README.md)
records collection-time requests and decisions.

[Homelab](../README.md)
