# Homelab MCP server (read-only PostgreSQL)

An MCP server that lets an agent run read-only queries against the Forge
PostgreSQL database on Mission Control. It is published at
`https://mcp.thedevex.com/mcp`. The installed origin verifies the signed Cloudflare Access application assertion.
It then authenticates the MCP caller using a scoped bearer token or OAuth.

```text
MCP client ──HTTPS──▶ Cloudflare Access + Tunnel
             ──tunnel──▶ cloudflared on Mission Control
             ──▶ 127.0.0.1:8791 homelab-mcp.service  (Host/Origin check, rate limit, bearer token)
             ──unix socket, peer auth──▶ PostgreSQL forge_agent as role homelab_mcp (SELECT only)
```

Mission Control serves this endpoint with static credentials and Gemini OAuth.
The unit in this checkout selects the Rust server. The active service and its
resolved executable identify the version actually deployed.

## Files

| File | Purpose |
|---|---|
| `forge-mcp-db` | Server: MCP Streamable HTTP (JSON responses) at `POST /mcp`, plus `GET /healthz`. The Rust server uses `tokio-postgres`. |
| `forge-mcp/src/db/auth/` | Static bearer-token check, token-file loader, failed-attempt limiter. |
| `forge-mcp-oauth` | OAuth 2.1 authorization server (code + PKCE S256, refresh rotation, revocation), `DualAuth`, and a root-only CLI for clients, grants and the operator password. |
| `forge-mcp/src/db/presence/` | Optional authenticated heartbeat, bounded SQLite presence and private portal-reader authentication. |
| `forge-mcp/src/db/sql_guard.rs` | Defense-in-depth check that a query is one read-only statement. |
| `forge-mcp-tokens` | Root-only CLI for issuing, listing, rotating and revoking static agent credentials. |
| `homelab-mcp.service` | Hardened systemd unit. |
| `server.example.json` | Config template for `/etc/homelab-forge/mcp/server.json`. |
| `sql/grant-mcp-readonly.sql`, `sql/verify-mcp-readonly.sql` | Grant and verify the SELECT-only reader. |

## Tools

| Tool | What it does |
|---|---|
| `get_task` | Look up the brief by task UUID. Request an assignment or metadata section on demand. |
| `query` | Runs one `SELECT`, `WITH`, `VALUES`, `TABLE`, `EXPLAIN` (without ANALYZE) or `SHOW` statement and returns one page of rows. |
| `list_tables` | Lists the tables and views the role can read, with an optional `schema` filter. Paginated the same way as `query`. |
| `describe_table` | Lists the columns, types, nullability and defaults of one readable table. |

### Task handoffs and pagination

Pass the task UUID in handoffs. Call `get_task` with `{"id":"<task-uuid>"}`
for title, status, mode and assigned profile. Request `"section":"assignment"`
for the prompt and acceptance criteria, or `"section":"metadata"` for project,
source revision, workflow, task kind and revision. Use a narrow `query` for
specific events. Long text follows the server cell limit. SQL `substring` can
retrieve additional text by offset.

Query and catalog tools return compact JSON in one MCP text block by default.
Column names appear once. For example, one complete page looks like this.

```json
{"columns":["id","status"],"rows":[[1,"done"]]}
```

- Compact pages default to at most 10 rows and 8 KiB of serialized page data.
- Pass `next_cursor` back with the same SQL or schema filter and page size.
  A terminal page omits the cursor. A truncated page without a cursor has
  reached a server bound. Narrow the request to continue.
- `"view":"structured"` places the same compact data in `structuredContent`.
- `"view":"full"` returns named rows, counts, offsets and cursor metadata in both
  MCP representations. It uses the configured page size, normally 100. Explicit
  page sizes in all views are capped by `max_rows`.

- Add an `ORDER BY` on a unique key; without one PostgreSQL may return rows in a different order on each call.
- `SELECT`/`WITH`/`VALUES`/`TABLE` statements page through the unmodified statement with a server-side `DECLARE` cursor: `MOVE` skips to the offset and `page_size + 1` rows are fetched. No SQL is built around your statement. `EXPLAIN` and `SHOW` return one page only.
- Each page runs in its own read-only transaction, so pages reflect the data at the time of each call.
- Cursors are HMAC-signed with a per-process key and bound to the tool, the token, the exact SQL (or schema filter) and the page size. A tampered cursor, a cursor sent with different arguments or by another token, or one older than one hour (`cursor_ttl_seconds`) is rejected. Cursors stop working when the service restarts; start again without a cursor.
- If a page would exceed `max_response_bytes`, fewer rows are returned and `next_cursor` continues from the first row not returned. Offsets are capped at `max_offset` (1,000,000).

The compact catalog lists schema and table names. Column descriptions show names
and types. Request `view: full` for table type, nullability and defaults.

## Optional authenticated connection presence

Presence is disabled by default. Enabling it adds `heartbeat` for mapped,
authenticated `read` principals. Its annotations are **`readOnlyHint: false`**,
`destructiveHint: false` and `idempotentHint: true`: it changes only a local
last-seen timestamp. `get_task`, `query`, `list_tables` and `describe_table` are read-only.
Presence never writes PostgreSQL, claims work or advertises execution readiness.

Add this optional object to the root-managed server configuration, replacing the
example IDs with actual static-token IDs or OAuth **client** IDs:

```json
{
  "presence": {
    "enabled": true,
    "store_path": "/var/lib/homelab-forge/mcp/presence.sqlite3",
    "reader_token_file": "/etc/homelab-forge/mcp/presence-reader.token",
    "subjects": {
      "static:0123456789ab": {"agent_id": "dot", "label": "Dot"},
      "oauth:hmcpc_0123456789abcdef": {"agent_id": "gemini", "label": "Gemini"}
    }
  }
}
```

Only administrators configure subjects. Token names, OAuth grant IDs and caller
labels cannot select an identity. Several credentials may map to the same agent
ID when labels agree. Up to 16 subjects/agents are accepted; IDs are lowercase
ASCII identifiers up to 64 characters and labels are printable text up to 80
characters/160 UTF-8 bytes. Keep Dot, Gemini, Grok, Muse and the primary Codex
orchestrator distinct from each other and from native execution profiles.

A mapped client sends this actual call every 60 seconds while connected:

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"heartbeat","arguments":{}}}
```

A compact heartbeat acknowledges `{"state":"online"}`. Request `"view":"full"`
for agent ID, label, timestamp and freshness intervals. The authenticated
principal determines the agent identity.

Times come from the server. A real observation stays `online` for 180 seconds,
then becomes `stale`; a mapped agent with no call is `never`. No background timer,
SQL query, tools listing, portal read or service restart creates a heartbeat.
Same-second calls coalesce. SQLite stores only agent IDs and server timestamps,
keyed by configured agent ID; token/OAuth grant rotation cannot grow the roster.
Removed agents are pruned at startup; retained agents keep their observations.

The existing systemd `StateDirectory=homelab-forge/mcp` supplies the service-owned
parent directory. It must already exist and not be writable by other users.
The SQLite file is private `0600`, limited to the 16-agent roster and a 1 MiB file
ceiling. It cannot reuse an existing authentication file or OAuth database.
When selected, unsafe/unavailable presence state or reader credentials fail
startup explicitly. No SQL migration or grant change is part of this feature.

The portal **host backend** reads `GET /internal/agent-presence` on the same
loopback listener with a dedicated bearer from `reader_token_file`. Provision
this separate 32–256 character URL-safe secret privately for both services;
restart both consumers when rotating it. Never put it in browser code, a URL,
logs or committed configuration. It is neither an MCP token nor OAuth access.
The endpoint requires a loopback peer and Host `localhost`, `127.0.0.1` or `[::1]`
(optionally with the actual listener port). It rejects `CF-Connecting-IP`,
`Origin`, duplicate Host headers and query parameters. Thus a tunneled request
cannot become an internal read, even with a valid reader token. Existing public
MCP/OAuth Host, Origin, authentication and rate controls remain unchanged.
Reader authentication failures use the existing bounded failure limiter.

The response includes all configured agents and no auth subjects or capabilities:

```json
{"version":1,"agents":[{"agent_id":"dot","label":"Dot","state":"online","last_seen_at":"2026-11-27T12:00:00Z"},{"agent_id":"gemini","label":"Gemini","state":"never","last_seen_at":null}]}
```

Responses use `Cache-Control: no-store`. The reader cannot write presence or use
its secret to call MCP. Disabled/unavailable presence returns `503`; the portal
must distinguish that from a successful `never` observation. No Cloudflare or
worker changes are required by this implementation.

## Security model

- **Authentication.** Every `/mcp` request needs `Authorization: Bearer hmcp_<id>_<secret>`. A missing or bad token gets `401` with `WWW-Authenticate: Bearer realm="homelab-mcp"` (plus `error="invalid_token"` when a token was sent).
- **Token storage.** Tokens carry 256 random bits. New credentials use a domain-separated SHA-256 verifier with a random 128-bit salt. The verifier store at `/etc/homelab-forge/mcp/tokens.json` is `root:homelab_mcp 0640`. Existing unsalted records remain valid until rotation.
  - The server refuses the file if it is group-writable or world-accessible. If the file is unreadable or invalid, the server rejects every request until it is fixed.
  - It reloads the file whenever it changes, so issuance, rotation and revocation take effect without a restart once the updated server is active.
- **Expiry and scopes.** Every token expires (90 days by default on issuance, 30 days on rotation, maximum 365) and carries a scope. Only `read` exists. The optional heartbeat additionally requires an administrator-configured authenticated identity mapping.
- **Rate limiting.** 10 failed attempts within 60 s from one client lock that client out for 5 minutes (`429` with `Retry-After`). A global ceiling of 120 failures per minute applies on top.
  - The client key is the `CF-Connecting-IP` header, used only when the TCP peer is loopback (cloudflared). It is used only to group failures, never as an identity.
- **Host and Origin checks.** `Host` must be in `allowed_hosts`, otherwise the response is `421`. A request that sends `Origin` must match `allowed_origins`, which is empty by default; otherwise the response is `403`. This blocks DNS rebinding and browser pages. Agents don't send `Origin`.
- **Database boundary.** This is the real security boundary:
  - The server connects as `homelab_mcp`. It has `SELECT` on a curated table list (the same list the Muse reader gets), no `CREATE`, owns nothing and belongs to no roles.
  - The role defaults to `default_transaction_read_only=on`.
  - Each SQL tool call runs in its own `READ ONLY` transaction with `statement_timeout` (5 s) and `lock_timeout`, and the transaction is always rolled back.
  - Rows are fetched only up to the cap. Long cells are truncated, and the response size is capped.
  - At most 4 queries run at once.
- **SQL guard.** The guard rejects multiple statements, writes, data-modifying CTEs, `SELECT INTO`, row locks, `EXPLAIN ANALYZE` and risky functions such as `pg_sleep`, `pg_read_file`, `dblink` and `set_config`. It is an early, readable rejection, not the boundary.
- **Process isolation.** The server binds loopback only (the config refuses anything else). It runs as the unprivileged `homelab_mcp` user with `ProtectSystem=strict`, an empty capability set, `IPAddressAllow=localhost`, a syscall filter and memory/task limits.
- **Logging.** Logs go to the journal: tool name, token id, status and duration. SQL text and tokens are never logged.

Known limits:
- Bearer tokens work with agents and CLIs that let you set a header: Claude Code, Cursor, Codex and scripts.
- Hosted connectors that only support OAuth (Gemini custom apps, claude.ai, ChatGPT) use the OAuth layer below with a pre-registered client; there is no dynamic client registration.
- Only one scope exists, so all tokens see the same tables.

## First installation on Mission Control

The database gateway is the `db` feature of `src/rust/interfaces/forge-mcp`. Run these first-install steps from a checkout of the reviewed commit. An upgrade reuses the provisioned account, configuration, credentials and database grants. Steps 2 and 3 change the
live database, so take a backup first (`sudo src/resources/deploy/mission-control/backup-postgres.sh`).

1. Create the service user and install the release:

   ```bash
   sudo useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin homelab_mcp
   release=/opt/homelab-forge/mcp/releases/$(date -u +%Y%m%dT%H%M%SZ)-$(git rev-parse --short HEAD)
   sudo install -d -m 0755 "$release"
   export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/src/rust/target}"
   cargo build --manifest-path src/rust/interfaces/Cargo.toml --locked --release -p forge-mcp --features db --bins
   cargo build --manifest-path src/rust/infrastructure/Cargo.toml --locked --release -p forge-host --no-default-features --features services --bin forge-services
   sudo install -m 0755 "${CARGO_TARGET_DIR:-src/rust/target}"/release/{forge-mcp-db,forge-mcp-tokens,forge-mcp-oauth,forge-services} "$release"/
   sudo ln -sfn "$release" /opt/homelab-forge/mcp/current
   sudo install -d -m 0750 -o root -g homelab_mcp /etc/homelab-forge/mcp
   sudo install -m 0640 -o root -g homelab_mcp src/resources/deploy/mission-control/mcp-postgres/server.example.json /etc/homelab-forge/mcp/server.json
   ```

2. Create the database role. Peer authentication over the Unix socket maps OS user `homelab_mcp` to the role of the same name, so no password and no HBA change are needed:

   ```bash
   sudo -u postgres psql -X -v ON_ERROR_STOP=1 -d postgres -c "
     CREATE ROLE homelab_mcp LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION CONNECTION LIMIT 8;
     ALTER ROLE homelab_mcp SET default_transaction_read_only = on;
     ALTER ROLE homelab_mcp SET statement_timeout = '5s';"
   ```

3. Grant read access and verify it. The script ends by running `verify-mcp-readonly.sql`:

   ```bash
   sudo -u postgres psql -X -d forge_agent -f src/resources/deploy/mission-control/mcp-postgres/sql/grant-mcp-readonly.sql
   ```

4. Create the first token. It is printed once, so copy it into the agent's secret store:

   ```bash
   sudo /opt/homelab-forge/mcp/current/forge-mcp-tokens create --name "agent laptop" --ttl-days 90
   ```

5. Install and start the unit. Register it with the lifecycle script, using the inventory id `homelab-mcp`:

   ```bash
   mkdir -p /tmp/mcp-bundle && cp src/resources/deploy/mission-control/mcp-postgres/homelab-mcp.service /tmp/mcp-bundle/
   sudo /opt/homelab-forge/mcp/current/forge-services install homelab-mcp /tmp/mcp-bundle
   curl -s -H 'Host: 127.0.0.1:8791' http://127.0.0.1:8791/healthz          # {"status": "ok"}
   curl -s -o /dev/null -w '%{http_code}\n' -H 'Host: 127.0.0.1:8791' -X POST http://127.0.0.1:8791/mcp   # 403 when Access is enabled
   ```

## Cloudflare routing and application identity

Forge reconciles the existing tunnel's dispatch route and its MCP/OAuth fallback with the same Access application audience. Supply the Zero Trust team, MCP application audience and the tenant's public signing JWKS in the origin policy. The machine unit reads `/etc/homelab-forge/mcp/access-policy.json`. The gateway Helm release mounts its public policy read-only.

A protected smoke check exercises both boundaries. A request directly to the configured dispatch origin without an Access assertion returns HTTP 403 with `ingress_identity_required`. A request admitted by Access still needs an MCP bearer or authorized OAuth grant. A client with both credentials can call its granted tools. The database role and tool grants continue to apply after authentication. See the [Forge tunnel and gateway declaration](../../k8s/README.md#k3s-postgresql-administration-and-the-existing-cloudflare-tunnel).

## Client configuration

The client must already have an Access application session or present the application’s approved service credentials to Cloudflare. Keep the MCP token in an environment variable such as `HOMELAB_MCP_TOKEN`, not in a committed file.

Cursor (`~/.cursor/mcp.json` or `.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "homelab-postgres": {
      "url": "https://mcp.thedevex.com/mcp",
      "headers": { "Authorization": "Bearer ${env:HOMELAB_MCP_TOKEN}" }
    }
  }
}
```

Claude Code:

```bash
claude mcp add --transport http homelab-postgres https://mcp.thedevex.com/mcp \
  --header "Authorization: Bearer $HOMELAB_MCP_TOKEN"
```

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.homelab-postgres]
url = "https://mcp.thedevex.com/mcp"
bearer_token_env_var = "HOMELAB_MCP_TOKEN"
```

Clients that only speak stdio, such as Claude Desktop, can use the `mcp-remote` bridge:

```json
{
  "mcpServers": {
    "homelab-postgres": {
      "command": "npx",
      "args": ["-y", "mcp-remote", "https://mcp.thedevex.com/mcp",
               "--header", "Authorization:Bearer ${HOMELAB_MCP_TOKEN}"],
      "env": { "HOMELAB_MCP_TOKEN": "hmcp_..." }
    }
  }
}
```

## Agent credential operations

Activate the updated MCP server and token CLI together through the reviewed
release workflow before issuing salted credentials. Use one static credential
ID per enrolled agent. The `read` scope continues to use the restricted
`homelab_mcp` PostgreSQL role.

```bash
sudo /opt/homelab-forge/mcp/current/forge-mcp-tokens create \
  --name "ci agent" --ttl-days 30 --output /run/ci-agent.token
sudo /opt/homelab-forge/mcp/current/forge-mcp-tokens list --json
```

Issuance with `--output` writes the bearer once to a new owner-only file.
Choose an operator-owned directory protected from other writers. Deliver the
file's contents through the recipient's approved secret channel, then remove
the handoff file. The verifier store keeps the stable ID, scope, dates, salt
and verifier. For agents that report presence, bind the ID once through the
administrator-managed `static:<id>` subject mapping.

```bash
sudo /opt/homelab-forge/mcp/current/forge-mcp-tokens rotate TOKEN_ID \
  --ttl-days 30 --overlap-hours 1 --output /run/ci-agent-next.token
sudo /opt/homelab-forge/mcp/current/forge-mcp-tokens finish-rotation TOKEN_ID ROTATION_ID
sudo /opt/homelab-forge/mcp/current/forge-mcp-tokens revoke TOKEN_ID
```

Rotation preserves the token ID, scope and presence binding. The previous
credential can work for up to the configured overlap, capped at 24 hours and
at its original expiry. Distribute and verify the replacement before finishing
that rotation. Use `--overlap-hours 0` for immediate replacement. Revocation
blocks both the current and previous credential and preserves the audit record.
Remove the associated presence mapping when offboarding an agent from the roster.
OAuth credentials have their own lifecycle.

### Credential administration API

The optional `homelab-mcp-credential-admin.service` serves HTTP over
`/run/homelab-mcp-admin/api.sock`. The kernel verifies the peer UID, and the
credential Bridge admits local root callers. The CLI and HTTP adapter submit
typed envelopes to the same Bridge and share the verifier-store mutation lock.

Every credential operation uses `POST /forge/v1/dispatch`. Send
`Forge-Envelope-Version: 1`, `Forge-Contract-Version: 1`, a unique
`Forge-Request-Id`, and one `Forge-Destination` from the table. The
destination selects the binding and the type of arguments accepted under
`payload`. Send the envelope as `application/json`.

| Forge-Destination | JSON envelope | Result |
|---|---|---|
| `agent-credentials.create` | `{"payload":{"name":"ci agent","ttl_days":30}}` | 201 with credential metadata and `handoff_file` |
| `agent-credentials.list` | `{"payload":{}}` | 200 with metadata for all credential IDs |
| `agent-credentials.rotate` | `{"payload":{"id":"TOKEN_ID","ttl_days":30,"overlap_hours":1}}` | 200 with replacement metadata and `handoff_file` |
| `agent-credentials.finish-rotation` | `{"payload":{"id":"TOKEN_ID","rotation_id":"ROTATION_ID"}}` | 200 with a retirement result |
| `agent-credentials.revoke` | `{"payload":{"id":"TOKEN_ID"}}` | 200 with the revoked record. Repeats retain the original revocation time. |

After the reviewed release activates the binary with
`--credential-admin-socket`, install and start the optional unit on the MCP
host.

```bash
sudo install -m 0644 src/resources/deploy/mission-control/mcp-postgres/homelab-mcp-credential-admin.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now homelab-mcp-credential-admin.service
sudo curl --fail-with-body --unix-socket /run/homelab-mcp-admin/api.sock \
  -H 'Forge-Envelope-Version: 1' -H 'Forge-Contract-Version: 1' \
  -H 'Forge-Destination: agent-credentials.create' -H "Forge-Request-Id: $(cat /proc/sys/kernel/random/uuid)" \
  -H 'Content-Type: application/json' -d '{"payload":{"name":"ci agent","ttl_days":30}}' \
  http://localhost/forge/v1/dispatch
```

The response carries the path to an owner-only file. Deliver its contents
through the recipient's approved secret channel and remove the file. Handoff
files live in the service runtime directory and can disappear when the service
stops. If a create or rotate response is lost, list credential metadata and
match its ID and issuance time with the private `credential-<id>-*.token`
files before retrying. Request IDs correlate calls. A retry can issue another
credential. If the credential changed and the handoff is unavailable, revoke
and reissue it or initiate a new rotation when allowed.

## Submit a task to the Forge event stream

Authorized clients discover `forge.work_submit` through `tools/list` and call
it over the existing authenticated `/mcp` session. The tool passes a plan
submission to the runner's `ide.work.submit` Bridge destination. The runner
pins the workflow policy and commits the task and the initial `queued` event
in one transaction. The result includes the task ID, status and event
sequence. Use `get_task` with that ID to follow its progress.

Enable the tool in the protected MCP server configuration with the
`task_submit` block in
[server.task-submit.example.json](server.task-submit.example.json). Grants
match the verified static bearer subject, project alias and agent profile. Use a
dedicated credential and load it as `task-submit.token` in the runner's
systemd credentials directory. Mount the same credential privately for MCP.
The runner restricts this credential to ordinary plan submissions. Existing
runner credentials keep their current permissions. The host already uses
runner port 18083. When the services are in separate pods, configure the
private HTTPS runner endpoint with the same `/v1/dispatch` path.

A call takes `project_alias`, `agent_profile`, the exact 40-character
`base_revision`, the selected 64-character `workflow_policy_digest`, `prompt`,
`acceptance_criteria`, and an `idempotency_key`. Reuse that key for retries of
the same task under the same subject. A timeout can leave the outcome
unknown, and replay returns the same committed task receipt. Accepted plans
are available to the existing planning workers.

## Authenticated PostgreSQL administration

The MCP server dispatches PostgreSQL operations through its existing bearer
authentication at `POST /forge/v1/dispatch`. The versioned
`Forge-Destination` header selects a typed Bridge binding. The payload supplies
the target and arguments. Each grant authorizes one verified subject on one
schema and table for a defined list of destinations.

Enable the gateway by adding a `postgres_admin` block to the host's protected
`server.json`. The example subject is a placeholder for an existing token ID.

```json
{
  "postgres_admin": {
    "dsn": "host=/var/run/postgresql dbname=homelab user=homelab_mcp_writer",
    "grants": [
      {
        "subject": "static:000000000001",
        "target": {"schema": "app", "table": "notes"},
        "destinations": [
          "postgres.table.create",
          "postgres.column.add",
          "postgres.row.delete"
        ]
      }
    ]
  }
}
```

Use `static:<token-id>` or `oauth:<client-id>` for the subject. An OAuth client
grant applies to every token authenticated as that client. Remove a grant from
the server configuration and restart the service to remove that access. The
writer DSN selects the database. The Kubernetes profile uses a cluster Service
DNS name and a mounted password file. The host profile accepts one local
socket or numeric loopback address. See the [K3s deployment](../../k8s/README.md#k3s-postgresql-administration-and-the-existing-cloudflare-tunnel). Provision a dedicated PostgreSQL login with permissions
limited to its intended objects. Table creation requires `CREATE` in the
target schema. Column addition requires table ownership. Deletion requires
`DELETE` on the table and `SELECT` on its primary-key columns. The gateway
rejects superusers, roles that can create databases or roles, roles that can
bypass row-level security, and roles with server-wide write or file access.

Send `Authorization: Bearer …`, `Content-Type: application/json`,
`Forge-Envelope-Version: 1`, `Forge-Contract-Version: 1`, a unique
`Forge-Request-Id`, and one of the following `Forge-Destination` values.

| Forge-Destination | JSON envelope | Result |
|---|---|---|
| `postgres.table.create` | `{"payload":{"target":{"schema":"app","table":"notes"},"columns":[{"name":"id","type":"bigint","identity":true}],"primary_key":["id"]}}` | 201 with `{"created":true}` |
| `postgres.column.add` | `{"payload":{"target":{"schema":"app","table":"notes"},"column":{"name":"archived_at","type":"timestamptz"}}}` | 200 with `{"added":true}` |
| `postgres.row.delete` | `{"payload":{"target":{"schema":"app","table":"notes"},"key":{"id":42}}}` | 200 with `{"deleted":true,"key":{"id":"42"}}`, or `{"deleted":false,"key":null}` |

A delete requires every column of the database's primary key. Forge binds the
values and returns the actual deleted key as text. Supported key types include
integer types, UUID, text, varchar, boolean and numeric. Delete targets must be
ordinary non-partitioned tables without row-level security, application DELETE
triggers or rules, or foreign-key actions that modify dependent rows. Creation
and column addition accept the same column type names as
`forge-k8s postgres-render`. Forge runs each operation in one transaction.
Request IDs correlate calls. If a commit response is lost, inspect the target
before retrying.


## Tests

```bash
cargo test --manifest-path src/rust/interfaces/Cargo.toml --locked -p forge-mcp --features db
```

The main backend suite runs a disposable PostgreSQL fixture. During a release,
also exercise the Rust server over HTTP with a disposable MCP reader, including
pagination, decimal and interval values, static-token revocation and Gemini OAuth.

## OAuth 2.1 (Gemini custom apps and other hosted connectors)

Enable with `"oauth": {"enabled": true}` in `server.json` (issuer defaults to
`https://mcp.thedevex.com`). Static `hmcp_` tokens keep working unchanged; `/mcp`
accepts either a static token or an OAuth access token (`hmcpat_...`), and both
map to the same read-only scope and database role.

| Endpoint | Purpose |
|---|---|
| `GET /.well-known/oauth-protected-resource` (and `/mcp` suffix) | RFC 9728 metadata; also advertised in the 401 `WWW-Authenticate` `resource_metadata` parameter. |
| `GET /.well-known/oauth-authorization-server` | RFC 8414 metadata. No `registration_endpoint`: clients are pre-registered. |
| `GET/POST /oauth/authorize` | Validates client, redirect URI (Google `oauth-redirect{,-sandbox,-test}.googleusercontent.com` `/r/` and `/a/` prefixes only), `response_type=code`, PKCE `S256` (required) and `scope=read`; shows a read-only consent page; the operator signs in with the single operator password (scrypt hash, CSRF cookie + HMAC field, lockout after 5 failures). Redirects with a single-use code valid 60 s. |
| `POST /oauth/token` | `authorization_code` (code, redirect_uri, PKCE verifier, client secret via `client_secret_post` or `client_secret_basic`) and `refresh_token`. Access tokens last 1 h, refresh tokens 90 days and rotate on every use; replaying a used refresh token or code revokes the whole grant. |
| `POST /oauth/revoke` | RFC 7009. Revoking a refresh token revokes its grant; always 200 after client auth. |

State: client records (secret SHA-256 only) in `/etc/homelab-forge/mcp/oauth-clients.json`,
the operator scrypt hash in `/etc/homelab-forge/mcp/operator.json` (both
root:homelab_mcp 0640), and hashed codes/grants/tokens in
`/var/lib/homelab-forge/mcp/oauth.sqlite3` (systemd `StateDirectory`, 0700).

```sh
sudo ./forge-mcp-oauth operator set-password --generate /root/homelab-mcp-operator-password.txt
sudo ./forge-mcp-oauth client create --name gemini --secret-file /root/homelab-mcp-gemini-oauth-client.txt
sudo ./forge-mcp-oauth client list
sudo ./forge-mcp-oauth grant list
sudo ./forge-mcp-oauth grant revoke <grant_id>          # or: grant revoke-client <client_id>
sudo ./forge-mcp-oauth client revoke <client_id>
```

The CLI prints only ids; secrets go to new 0600 files and are never echoed.

Gemini: Settings, Connected Apps, Custom apps, Add a custom app; URL
`https://mcp.thedevex.com/mcp`; under Advanced features, Show more, paste the
client id and secret from the client file; approve the consent page with the
operator password.
