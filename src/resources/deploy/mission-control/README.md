# Mission Control service lifecycle (Superseded by K3s IaC)

> **Superseded (2026-12-09):** Mission Control workloads, PostgreSQL 16 (`database/postgres16`), NATS JetStream (`cicd/forge-jetstream`), Stage 1 Mac Node egress (`mac-egress/forge-mac-egress`), and storage/image hygiene CronJobs are now managed declaratively on K3s under [`src/resources/deploy/k8s/`](../k8s/README.md) backed by `/mnt/data/k3s-storage`.
> The pre-K3s `systemd` unit instructions and `/mnt/data/forge-homelab/*` host paths below (retired and swept on 2026-12-09) are retained strictly as historical migration reference. Do not run `setup-postgres.sh` or provision host units from this directory on the active K3s node.

Mission Control uses native systemd services. The [Forge IDE system inventory](../../docs/architecture/forge-ide-system-inventory.yaml) is the master list of services, TCP listeners, dependencies, and proposed components. Forge GPU continues to serve private SYCL inference.

## Inspect the deployment

Run the Rust `forge-services` binary from the Homelab checkout so it can find the service inventory. Set `FORGE_SERVICES_INVENTORY` to the inventory path when invoking it from elsewhere.

```bash
forge-services list
forge-services status
forge-services status forge-ide-web-host
```

`list` reads the inventory. `status` checks systemd and local TCP listeners on Mission Control.

## Install, update, or remove a service

Prepare a reviewed bundle containing the unit file and the drop-ins registered for that service. Put the release binaries, assets, and configuration at the paths referenced by the unit before invoking the service manager. For the Forge IDE web host, use this bundle layout.

```text
bundle/
  homelab-web.service
  homelab-web.service.d/
    40-chat-release.conf
```

Use the component ID from the inventory.

```bash
sudo forge-services install forge-ide-web-host /path/to/bundle
sudo forge-services update forge-ide-web-host /path/to/bundle
sudo forge-services delete forge-ide-web-host
```

- `install` installs the unit, enables it at boot, and starts it. Repeating the command with the same bundle keeps the running service in place.
- `update` verifies the bundle and restarts an active service when its unit files change. The script checks its registered TCP listeners after startup. On a reported failure, it attempts to restore the previous unit files and service state.
- `delete` stops and disables the unit and removes its registered unit files. Releases, application data, and other drop-ins stay on disk.

The initial managed units are the Forge IDE web host, its source agent, and the private inference tunnel. The web host requires the source agent, so removing the source agent also affects the IDE. Record a new service and its listener in the inventory before using the lifecycle script for it.

## PostgreSQL 16

Run these scripts on Mission Control. Setup uses Ubuntu packages to provision
the native `16/main` cluster, enables it at boot, and applies the Forge agent
migrations. Run setup again to apply newly registered migrations and verify the
installation. The cluster starts after the data mount becomes available.

```bash
sudo src/resources/deploy/mission-control/setup-postgres.sh
sudo src/resources/deploy/mission-control/setup-postgres.sh --check
sudo src/resources/deploy/mission-control/backup-postgres.sh
```

The data directory is `/mnt/data/forge-homelab/postgres`. Mission Control uses
the Unix socket at `/var/run/postgresql/.s.PGSQL.5432` and the `forge_agent`
database and peer-authenticated role. The schema belongs to `forge_agent_owner`.
The loopback TCP listener admits the `forge_gpu_worker` login to the agent
database using SCRAM. Forge reaches it through its outbound SSH forward.
The forwarding account uses `forge-postgres-worker-sshd.conf` to allow only the
loopback database target. The worker uses a private libpq password file.

The backup script publishes a local logical backup under
`/mnt/data/forge-homelab/postgres-backups` after restoring it into a disposable
database and checking the schema. The archive contains the Forge agent database.
Setup recreates its cluster and role definitions. Copy backups off the data
volume for recovery from disk loss.

See the [SQL directory](sql/README.md) for migrations and management queries.

## Forge agent runner

The [runner deployment guide](agent-runner/README.md) covers the native service,
IDE connection, durable run status, and event replay API.

## Later provisioning

The eventual K3s work can use the same service inventory. Forge GPU inference can draft the provisioning files, and Mission Control can validate and stage them for deployment.
