# Rust workspace layout

## Workspace inventory

The [Rust workspace index](../../src/rust/README.md#workspace-inventory) owns
the current package inventory and production dependency graph. Each peer has its
own manifest, lockfile and guide. Use the [shipping index](../../src/rust/workspaces.yaml)
for the iteration order and the [Makefile](../../Makefile) for build entry points.

The [peer workspace migration record](peer-workspace-migration-plan.md) explains
the cutover and retains its verification scope.
