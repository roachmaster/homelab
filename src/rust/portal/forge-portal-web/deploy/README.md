# Access-controlled HTTPS deployment

This is a single-operator IDE with Agents and a source workbench. Active
navigation is Agents, Workbench, Home and Design. Chat/Mail UI is inactive and
its stored history remains preserved. For an authenticated TLS proxy such
as Cloudflare Access, set `"session_auth": "trusted_proxy"` and the exact
`public_origin`. Agents opens after proxy sign-in. Workbench opens the
source tools. Sessions last 30 minutes and are automatically
re-established on reload after expiry or restart. They are not durable or isolated
user accounts. Work/Usage and Studio require separately configured relays and
grants; managed writes require explicit project opt-in and native authorization.
No arbitrary remote shell is exposed.

```text
Browser → HTTPS + access policy → local tunnel/proxy → loopback web host
             public origin          original Host       session + CSRF
                                                          ↓ mTLS
                                                    loopback agent
                                                          ↓
                                               allowed source snapshot
```

The last qualified live `95651a5` deployment on 23 November 2026 used ABI13/schema26,
configured Work/Usage/workspace persistence, no Studio relay and a read-only
`homelab` project. See [implementation status](../../../../../docs/design/implementation-status.md)
for evidence boundaries. Later source/documentation changes are not a rollout.
The legacy `chat` host block now configures workspace persistence only; it cannot
enable retired Chat/Mail UI or inference commands.

## Build and stage

Read the root and workspace READMEs. Use a current stable Rust toolchain with the
WASM target, fetch locked dependencies, then run workspace tests, `make ui-check`
and `make ui-qa`. Browser QA requires sandbox-enabled Chrome and the pinned npm
dependencies; localhost browser acceptance is separate from deployed HTTPS
verification. Source must remain unchanged during the final fingerprinted run.

Build the candidate with Cargo `--release --locked -p forge-portal-web --features host,studio-mount,playtest-mount --bin forge-ide-web-host`, and
copy the ABI15 generated asset bundle **including its manifest** as one unit. Build
and update `forge-agent` separately when its code/configuration or wire contract
changes. A Web-only replacement may retain the existing agent only after exact
used DTO/codec/route compatibility is verified. The host
verifies the manifest; never regenerate individual live files. Keep immutable
release directories containing binaries, assets, source snapshot and hashes.
Copy only tracked source files into the inspection snapshot, excluding operational
configuration and credentials. Point the agent at the real snapshot directory:
the final project root must not be a symlink. Keep an old release for rollback.

## Configure

Provision a private CA and separate server/client certificates, DER-encoded X.509
and PKCS#8 keys, with serverAuth/clientAuth usages. The server certificate must
match its configured server name. Trust that CA only in the two applications;
there is no need to modify OS/browser trust stores. Record expiration and rotate
before expiry. Do not reuse the Cloudflare tunnel token for mTLS or browser auth.

Use the [agent configuration](../../../authoring/forge-agent/README.md) with a loopback bind,
one peer leaf and explicit project aliases. Use the [web configuration](../HOST.md)
with its own loopback bind, matching node/incarnation and exact `public_origin`.
Restrict the peer and browser catalog to the same intended projects. Never expose
a home directory or filesystem root. Inspection can reveal source metadata and
is not secret redaction; only `.git` and `target` are excluded by default.

Run the two services under separate unprivileged system users. Root-owned
configuration directories should be readable only by the corresponding group;
private keys must not be readable by other services or users. Grant read-only
access to the release. Useful systemd settings include:

```ini
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
CapabilityBoundingSet=
UMask=0077
Restart=on-failure
RestartSec=2
```

Trusted-proxy mode does not need `--pairing-file` or an operator pairing command.
The backend must remain loopback-only and the upstream proxy must enforce access
on every route, including `/forge/v1/dispatch`. Do not substitute client-supplied
identity headers for the proxy policy. The installed origin loads its public trust
document from `FORGE_ACCESS_POLICY_FILE`. It verifies a signed assertion for the
configured team and audience and matches the person's subject to `operator_subject`
before it serves assets or starts the shared single-operator session.

For local deployments that retain default pairing mode, use a private systemd
runtime directory and `--pairing-file` as described in the host README. Restarting
either mode invalidates the previous session.

## Verify and switch

1. For a new installation, start the agent and candidate web service on unused
   loopback ports. For an existing deployment, record which units actually need
   replacement and preserve the others. Confirm
   listener ownership, restricted file modes and service startup.
2. Fetch every static asset using the configured Host and compare its hash with
   the staged bundle. Wrong Host/Origin, inspection without a session and bad CSRF
   must fail.
3. In trusted-proxy mode, send an initial Resume through the local proxy with
   the exact HTTPS Origin and no session cookie. Verify automatic admission and
   a Secure/HttpOnly/SameSite cookie, then inspect the allowed snapshot through
   the real mTLS agent. Inspect without a session or with bad CSRF must fail.
   Verify automatic browser connection with no Pair request or code entry.
   Keep session material only in memory.
4. Preserve the existing proxy/service configuration, then switch its origin to
   the already-healthy web service. Verify through that exact local proxy path.
   A TCP bridge preserves Host/Origin; an HTTP proxy must not rewrite them and
   must supply Content-Length for command bodies. Chunked requests are rejected.
5. Check public HTTPS still enforces the existing access policy. Perform a real
   authenticated browser journey when credentials are available; an Access login
   page alone does not prove the downstream authenticated flow. Record this gap
   explicitly when it cannot be exercised.
6. Record the intended restart count before switching. Avoid an additional
   production restart merely to repeat verification. Confirm a fresh Resume
   reconnects without generating a pairing file. Enable newly installed units
   for boot only after checks pass. Save safe evidence:
   source revision/diff hash, binary/asset hashes, test results, service state,
   source snapshot and credential expiration. Never save session/token contents.

## Rollback

Keep the old origin running until the new route is verified. Restore the saved
proxy origin and restart only the bridge, then confirm its old response before
stopping the candidate. No DNS or tunnel credential change is needed when the
public tunnel still points at the same local bridge. For later Forge releases,
restore the matching Web binary/assets/config as a unit. Restore/restart the
agent only if that rollout changed its contract or configuration; preserve
unaffected API, database and worker services. Trusted-proxy sessions reconnect on reload.

This recipe is operational guidance, not an automatic deployment target or
multi-user production certification. The applications still serve synchronously,
with bounded requests and volatile sessions. The local TLS proxy and host users
remain responsible for protecting the origin policy, credentials and release files.
