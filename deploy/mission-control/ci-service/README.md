# Mission Control `forge-ci-service` Deployment & Cutover Template

> **Template only — NOT enabled or started automatically.**  
> Muse handles host installation, migration rehearsal, and cutover on Mission Control (`mc`) after Leonardo's explicit go.

## Observed Mission Control Baseline (2026-12-01 Read-Only Audit)

- `jenkins.service` & `forge-jenkins-ci-agent.service`: both `masked` / `inactive (dead)` since `2026-12-01 04:10:48–04:10:51 UTC`. Last sudo invocation ran `/usr/local/libexec/forge-native-ci-check <action_id>`.
- `forge-external-delivery.service`: `inactive (dead)` since `2026-11-27 20:08:42 UTC` (legacy Python runner).
- `forge-publication-worker.service` (`PID 2263699`): `active (running)` using `/opt/homelab-forge/releases/event-rust-400615c20f6a/bin/forge-publication-worker`, config `/etc/homelab-forge/coding-worker/rust-v4-400615c20f6a-publication-ready.json`, pointing to `post_merge_jenkins_delivery_config: /etc/homelab-forge/coding-worker/rust-v4-19a64e198d44-delivery.json` (`verification_profile: "forge-sdlc-jenkins-v4"`, `verifier: /opt/forge-ci/native-verifier-ca0885d51221a08d/forge-native-ci-check`, `results_root: /var/lib/forge-provisioning/delivery-ci-results`).

### Host Prerequisites for Bring-Up

1. **Loopback port (`127.0.0.1:8792`)**: dedicated port for `forge-ci-service` (portal web server stays on `127.0.0.1:8788`, MCP on `8791`).
2. **Service user & sudoers**: runs as `User=jenkins` / `Group=jenkins` and invokes `/usr/bin/sudo -n -- /usr/local/libexec/forge-native-ci-check <action_id>` using `/etc/sudoers.d/forge-native-ci-check` (`Defaults!/usr/local/libexec/forge-native-ci-check env_keep += "BUILD_NUMBER JOB_NAME"` and `jenkins ALL=(root) NOPASSWD: /usr/local/libexec/forge-native-ci-check *`). The supervisor exports `BUILD_NUMBER` (`run_number`) and `JOB_NAME=forge-native-candidate` alongside `FORGE_ACTION_ID` and `FORGE_GATE_MANIFEST_SHA256`.
3. **Bearer token**: store a host-generated `>=32`-char secret in `/etc/homelab-forge/ci-service/token` (`0600 jenkins:jenkins`, referenced by `token_file` in `ci-service.example.json`).
4. **Privileged verifier rebuild**: host `/usr/local/libexec/forge-native-ci-check` (Nov 28 `b14f873a`) still emits legacy Python `unittest` for `phase[1]` (`script-tests`); rebuild and install `forge-native-ci-check` from current `main` (which aligns `script-tests` to Rust `forge-repo-tools` and pairs with SQL migration 59).

## Operation & Rollback

1. Install [ci-service.example.json](ci-service.example.json) at `/etc/homelab-forge/ci-service/config.json` and [forge-ci-service.service](forge-ci-service.service) in `/etc/systemd/system/`.
2. Dispatches authenticate with `Authorization: Bearer <token>` on `POST http://127.0.0.1:8792/forge/v1/dispatch` (`Forge-Destination: ci.verifier.submit`), supplying `gate_manifest_sha256` (real 64-hex SHA-256 over the closed v4 contract).
3. Inspect read-only build history at `GET http://127.0.0.1:8792/v1/history` (`Accept: application/json` or `text/html`).
4. **Rollback**: stop `forge-ci-service.service` and unmask/start `jenkins.service` — `forge-ci-verifier` stays untouched.
