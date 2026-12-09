# Forge Mac Node (Stage 1) — macOS 26 Headless Bring-Up & Hardening Runbook

This runbook records the complete architecture, security boundary, and four live macOS 26 / K3s integration findings discovered while bringing `forge-mac-node` online as a thin native Kubernetes egress node (`dedicated=mac-egress:NoSchedule`).

## 1. Security & Sensitive Data Boundary

Nothing committed to Git contains credentials, tokens, private keys, or personal account paths:

| Asset | Tracked in Git? | Required Location & Mode | Notes |
| :--- | :--- | :--- | :--- |
| `tools/macos/install-forge-mac-node` | Yes (`0755`) | Repo `tools/macos/` | Parameterized installer; resolves user, paths, and endpoints dynamically at runtime |
| `src/resources/deploy/k8s/examples/com.forgelab.forge-mac-node.plist` | Yes (`0644`) | Rendered to `/Library/LaunchDaemons/` | Contains only `__FORGE_*__` placeholders |
| `src/resources/deploy/k8s/examples/mac-node.example.yaml` | Yes (`0644`) | Template only | Uses RFC 5737 documentation IP (`198.51.100.10`) and `<MAC_USER>` placeholders |
| `~/.config/forge-mac-node/mac-node.yaml` | **Never** | Mac local (`0600`) | Operator's LAN K3s URL and local mirror/key paths |
| `~/.config/forge-mac-node/mac-mini.token` | **Never** | Mac local (`0600`) | Scoped K3s ServiceAccount JWT (`resourceNames: ["mac-mini"]`, `mac-egress` namespace) |
| `~/.config/forge-mac-node/k3s-ca.crt` | **Never** | Mac local (`0644`) | Cluster CA bundle verifying the K3s API server TLS certificate |
| `~/.ssh/forge_mac_egress_*_ed25519` | **Never** | Mac local (`0600`) | Per-repository read-only GitHub SSH deploy keys |

*Note on Forge repository rules:* `src/rust/infrastructure/forge-k8s/tests/static_helm_contract.rs` forbids `.sh` files anywhere under `src/resources/deploy/k8s/`. Host operator tooling lives outside the K8s chart tree under `tools/macos/install-forge-mac-node` without a `.sh` suffix.

## 2. Five Live Bring-Up Findings & Permanent Fixes

### Finding 1 — K3s `PUT /api/v1/nodes/<node>` HTTP 422 (`spec.podCIDRs` Immutability)
- **Symptom**: `forge-mac-node once` failed on initial claim of the Helm-precreated `Node` object with:
  `Node "mac-mini" is invalid: spec.podCIDRs: Forbidden: node updates may not change podCIDR except from "" to valid`.
- **Root Cause**: K3s's node controller assigns `spec.podCIDR` / `spec.podCIDRs` to the precreated `Node` before the Mac connects. Building a `PUT Node` body from scratch without carrying forward `existing.spec.podCIDR` and `existing.spec.podCIDRs` requests clearing an immutable field.
- **Resolution**: `build_node_object_json` in `forge_k8s::mac_node::kube_api` preserves `spec.podCIDR`, `spec.podCIDRs`, and existing metadata when updating an existing `Node` (merged in PR #126).

### Finding 2 — K3s `PUT /api/v1/nodes/<node>/status` Transient HTTP 409 Conflict on Wake
- **Symptom**: When waking `mac-mini` from `NodeStatusUnknown`, `PUT Node` succeeded (`200`), and the immediately following `PUT Node/status` intermittently returned `HTTP 409 Conflict` on the first pass before succeeding on the next retry.
- **Root Cause**: Transitioning a `Node` specification while `NodeStatusUnknown` causes K3s's node-lifecycle controller to mutate `metadata.resourceVersion` concurrently between `PUT Node` and `PUT Node/status`.
- **Resolution**: `serve_resilient` recovers automatically on the next cycle; for single-shot `once` ergonomics, `EnsureNode` in `kube_api.rs` can re-`GET` `/api/v1/nodes/<node>` once on `HTTP 409` during `PUT Node/status` to refresh `metadata.resourceVersion` and retry immediately.

### Finding 3 — macOS 26.5.2 Local Network Privacy (Apple TN3179) Blocks Non-Root Bare Binaries under `launchd`
- **Symptom**:
  1. Running `forge-mac-node once` from an interactive Terminal or SSH shell succeeded (`EXIT:0`).
  2. Loading `com.forgelab.forge-mac-node` as a user `LaunchAgent` (`gui/<uid>`) failed every 10s with `K3s API GET /api/v1/nodes/mac-mini failed` (`EHOSTUNREACH`).
  3. Moving the plist to `/Library/LaunchDaemons` **with `<key>UserName</key>` set to the non-root operator (`UID 501`)** also hung retrying `startup()` because `launchd` dropped privileges to `UID 501`.
- **Root Cause**: Under Apple TN3179 (*Understanding local network privacy*, macOS 15+ and macOS 26+), outbound sockets over broadcast-capable LAN interfaces (`en0`/`en1`) are permitted automatically only for:
  - Processes running as `UID 0` (`root`) system `LaunchDaemons`,
  - Processes descended from an interactive Terminal or `sshd` session, or
  - Attributable `.app` bundles carrying `CFBundleIdentifier` + `NSLocalNetworkUsageDescription` granted access in **System Settings → Privacy & Security → Local Network**.
  A bare Mach-O binary (`/usr/local/bin/forge-mac-node`) running under `launchd` as `UID 501` has no `.app` bundle identity, so the macOS network filter silently drops LAN packets with `EHOSTUNREACH` and never displays a permission prompt.
- **Resolution**: Run `/Library/LaunchDaemons/com.forgelab.forge-mac-node.plist` in the `system` domain without `UserName` (`UID 0`). (Alternative non-root paths if ever needed on an internal volume: configure TN3179's machine-wide `AllowedEthernetLocalNetworkAddresses` / `AllowedWiFiLocalNetworkAddresses` subnet exemption in `/Library/Preferences/com.apple.network.local-network.plist` and reboot, route over a `utun` tunnel interface, or package the binary inside a signed `.app` bundle.)

### Finding 4 — `UID 0` Git `safe.directory` (CVE-2022-24765) & External APFS `Owners: Disabled` (`noowners`)
- **Symptom**: Once `forge-mac-node` ran as a `UID 0` `LaunchDaemon`, K3s `Node` registration and `NodeLease` heartbeats turned green immediately (`Ready = True`), while root `git` access to `/Volumes/ForgeSSD/ide/mirrors/*.git` failed with:
  `fatal: detected dubious ownership in repository at '/Volumes/ForgeSSD/ide/mirrors/homelab.git'`.
- **Root Cause & Why User `--global` Config Fails**:
  - External macOS SSDs (`/Volumes/ForgeSSD`) mount by default with `Owners: Disabled` (`noowners`), dynamically reporting console-user (`UID 501`) ownership on `stat()`.
  - Because `Owners: Disabled` maps created files seamlessly back to the logged-in console user, `UID 0` writing `.bundle` artifacts and mirror packfiles into `/Volumes/ForgeSSD/ide/{bundles,mirrors}` does **not** create `root`-locked files or break Google Drive for Desktop (`UID 501`).
  - However, when `UID 0` invokes `git` (especially under `forge-mac-node`'s `EnvPolicy::Cleared` where `HOME` is unset), `stat()` reports `st_uid = 501 != euid 0`, tripping Git's `safe.directory` guard — and running `git config --global` as the non-root user only edits `/Users/<user>/.gitconfig`, which `UID 0` ignores.
- **Resolution**:
  1. `tools/macos/install-forge-mac-node` registers every configured `mirror_path` idempotently in `/etc/gitconfig`, `git config --system` (covering both `/usr/bin/git` and Homebrew `git`), and `HOME=/var/root git config --global`, then verifies both `env -i` daemon-mode and `HOME=/var/root` Git probes plus `diskutil info` `Owners: Disabled`.
  2. For defense-in-depth inside `forge_k8s::mac_node::egress::build_git_process_request`, pass `-c safe.directory=<repo_dir>` before `-C <repo_dir>` so `forge-mac-node` authorizes its own validated mirror path even on a host with an empty `/etc/gitconfig`.

### Finding 5 — macOS TCC (`SystemPolicyRemovableVolumes`) Denies the Daemon's Git Fetch (`Operation not permitted`)
- **Symptom**: With the node `Ready` and heartbeating, every `mac-egress-refresh` Job failed at its first egress step: pod status `FetchFailed` with `fetch failed for homelab: fatal: Unable to read current working directory: Operation not permitted`.
- **Root Cause**: The `UID 0` `LaunchDaemon`'s working directory sat in a TCC-protected location and the daemon binary held no removable-volume consent, so the spawned `git` could not even resolve its current working directory for a fetch against the mirrors on `/Volumes/ForgeSSD`.
- **Resolution**: Grant Full Disk Access to `/usr/local/bin/forge-mac-node` (System Settings -> Privacy & Security -> Full Disk Access; re-toggle after any rebuild of the ad-hoc-signed binary, because TCC keys consent to the binary identity) and set `<key>WorkingDirectory</key>` to `<string>/var/tmp</string>` in the `LaunchDaemon` plist. Restart the daemon; the next `mac-egress-refresh` Job then fetched, bundled, verified, and published cleanly.

## 3. One-Command Installation & Verification on macOS

1. Place `mac-node.yaml` (`0600`), `mac-mini.token` (`0600`), and `k3s-ca.crt` (`0644`) in `~/.config/forge-mac-node/` (outside Git).
2. Build `forge-mac-node` in release mode and run the installer from your operator account:

```sh
cargo build --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked --release -p forge-k8s --bin forge-mac-node
sudo ./tools/macos/install-forge-mac-node --binary src/rust/target/release/forge-mac-node
```

The installer validates the config, lints and installs `/Library/LaunchDaemons/com.forgelab.forge-mac-node.plist`, registers `safe.directory` for every configured mirror, bootstraps `system/com.forgelab.forge-mac-node`, verifies `Ready = True` and `NodeLease` renewal against K3s, runs both root Git probes, and reports the external volume's `Owners` mode.
