# Kubernetes (`k3s`) & Helm Capability

This directory contains deployment artifacts for Forge's `forge-k8s` capability and the stateless hello-world proof-loop microservice (`forge-hello-service`).

## Architecture (Zero Shell Scripts)

All cluster bootstrap (`k3s.install`, `helm.install_cli`, `k3s.kubeconfig`, `k3s.namespaces`, `k3s.status`, `k3s.resources`), Helm release management (`helm.template`, `helm.upgrade_install`, `helm.uninstall`, `helm.status`), static contract checks (`helm.contract_check`), and gated smoke verification (`k3s.service_health`, `k3s.live_smoke`) live inside [`src/rust/forge-k8s`](../../src/rust/forge-k8s) as synchronous `Task` implementations orchestrated over typed `IoClient` ports:

- `CliK3sClient` and `CliHelmClient` build explicit `argv` vectors and execute bounded subprocesses through `forge_clients::process::ProcessOps` (`TimeoutPolicy::Bounded`, no `sh -c`, no shell pipes).
- `PreparedGroup` bootstrap registration stages `K3sConfig` and `HelmConfig` (`deploy/k8s/examples/k8s-config.example.yaml`) with zero I/O before `Registry::freeze()`.
- Header-routed `Bridge` admission (`K8sAdmissionPolicy`) enforces caller authentication, namespace allowlists, and mutation authority prior to calling any `IoClient`.
- Kubernetes and Helm remain completely outside `forge-core`, `forge-services`, `forge-terminal` (default features), and `forge-ide`.

## Install a single K3s server

Run the local `forge-k8s` binary as root on the target host. Set site-specific
K3s server options in `/etc/rancher/k3s/config.yaml` before installing. The
Forge configuration selects the node name, kubeconfig mode, and readiness
timeouts. Its `k3s.data_dir` is a prerequisite directory check. Set the
actual K3s state location with `data-dir` in the K3s server configuration.

Review the upstream installer at `https://get.k3s.io` and record its SHA-256
digest. Supply that digest and the exact K3s release tag to the install command.

```sh
sudo forge-k8s install --i-understand-host-install \
  --version "$K3S_VERSION" --installer-sha256 "$INSTALLER_SHA256"
sudo forge-k8s status
```

The command reports success once the configured node is Ready. A repeat run
checks the installed version and node readiness.

## PostgreSQL on K3s

Run from a trusted checkout at the repository root with Helm 4 on `PATH`.
Use the Forge CLI for both stages. Installation uses the configured kubeconfig and requires permission to
create resources in the `database` namespace.

```sh
forge-k8s postgres-plan
sudo forge-k8s postgres-install
```

`postgres-plan` fetches the CloudPirates index into a temporary workspace,
searches Helm for the latest stable `cloudpirates/postgres`, and downloads that
version's archive. It dry-runs the upstream defaults locally, checks the values
exposed by that archive, generates the site overrides when missing, and renders
the chart with those overrides.

Review and track the outputs in `deploy/k8s/charts/postgres-release/`.

- `data.yaml` contains the editable database, storage and service overrides.
- `chart.lock.yaml` records the chart and PostgreSQL versions and the SHA-256
  hashes of the archive, values, and rendered manifest.
- `rendered.yaml` shows the Kubernetes resources with the Secret documents
  omitted. The chart generates credentials inside Kubernetes at install time.
- `postgres-<version>.tgz` is the local, Git-ignored archive. An installation
  from a fresh checkout automatically downloads the pinned version and checks
  the archive against the lock.

Rerun `postgres-plan` after editing `data.yaml` to refresh the render and lock.
Review the changed chart version and YAML before installing. `postgres-install`
checks the lock, dry-runs against K3s, and creates the initial release with Helm's
readiness wait. Helm rejects an existing release name. PostgreSQL uses an 8 GiB
`local-path` claim and the in-cluster endpoint `postgres.database.svc:5432`.

### Render a declarative PostgreSQL schema

Save a table definition as `schema.yaml`.

```yaml
database: homelab
tables:
  - name: notes
    columns:
      - { name: id, type: bigint, identity: true }
      - { name: title, type: text, not_null: true }
    primary_key: [id]
```

Preview or save the generated SQL without connecting to the database.

```sh
forge-k8s postgres-render --file schema.yaml
forge-k8s postgres-render --file schema.yaml > schema.sql
```

Apply the original YAML to keep its database selection. Forge uses the same
renderer for preview and apply.

```sh
sudo forge-k8s postgres-sql --file schema.yaml
```

The renderer creates tables. An existing table causes an error, which rolls
back the transaction. Specify `schema` on a table to use an existing namespace
other than `public`. Supported column types are `smallint`, `integer`, `bigint`,
`text`, `boolean`, `numeric`, `uuid`, `date`, `timestamp`, `timestamptz`, and
`jsonb`. Identity columns require an integer type. A YAML file can contain
either declarative `tables` or an explicit `sql` block.

### Run SQL against the installed PostgreSQL release

Save the SQL as a UTF-8 `.sql` file or use a YAML document like this:

```yaml
database: homelab
sql: |
  SELECT current_database(), current_user;
```

```sh
sudo forge-k8s postgres-sql --file query.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

Both formats default to the `homelab` database. YAML can select another
database on the same PostgreSQL instance. Forge streams the file contents
to `psql` in the `database/postgres-0` pod and returns its output. Use trusted
files up to 8 MiB. Forge supplies a single transaction and stops on SQL errors.
Leave transaction and connection control to Forge. Use statements supported
inside a transaction and leave out psql commands that reconnect or run external
programs. Check database state before retrying after a connection failure.

## Hello-World Proof Loop

1. Build container image from `deploy/k8s/containers/forge-hello-service.Dockerfile` (multi-stage Rust builder -> non-root UID 10001 runtime exposing `/hello`, `/healthz`, `/readyz`).
2. Pin the immutable image `@sha256:...` digest in `deploy/k8s/charts/forge-hello/values.yaml`.
3. Verify the four test tiers:
   - Tier 1 (`unit_contracts`): validators, argv builders, parsers, `DescribeCommand`, bootstrap & admission rejections.
   - Tier 2 (`component_workflows`): `MemoryProcessClient` + `MemoryFsClient` + `MemoryHttpProbeClient` driving every `forge-k8s` Task.
   - Tier 3 (`static_helm_contract`): static manifest & contract verification (`--ignored` runs real `helm lint`/`helm template` when `helm` is present).
   - Tier 4 (`live_k3s_smoke`): `#[ignore]` live cluster smoke gated by `FORGE_K8S_LIVE_SMOKE=1` with isolated timestamped namespace and confirmed cleanup.
