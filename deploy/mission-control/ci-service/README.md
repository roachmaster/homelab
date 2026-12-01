# Mission Control `forge-ci-service` Shadow & Cutover Template

> **Template only — NOT enabled or started automatically.**  
> Muse handles host cutover and service activation on Mission Control (`mc`) after Leonardo's explicit go.

## Observed Mission Control Baseline (2026-12-01 Read-Only Audit)

- `jenkins.service` & `forge-jenkins-ci-agent.service`: both `masked` / `inactive (dead)` since `2026-12-01 04:10:48–04:10:51 UTC`. Last sudo invocation ran `/usr/local/libexec/forge-native-ci-check <action_id>`.
- `forge-external-delivery.service`: `inactive (dead)` since `2026-11-27 20:08:42 UTC` (legacy Python runner).
- `forge-publication-worker.service` (`PID 2263699`): `active (running)` using `/opt/homelab-forge/releases/event-rust-400615c20f6a/bin/forge-publication-worker`, config `/etc/homelab-forge/coding-worker/rust-v4-400615c20f6a-publication-ready.json`, pointing to `post_merge_jenkins_delivery_config: /etc/homelab-forge/coding-worker/rust-v4-19a64e198d44-delivery.json` (`verification_profile: "forge-sdlc-jenkins-v4"`, `verifier: /opt/forge-ci/native-verifier-ca0885d51221a08d/forge-native-ci-check`, `results_root: /var/lib/forge-provisioning/delivery-ci-results`).

### Live-Host Mismatches Found During Inspection

1. `/home/lrocha/.config/forge/external-delivery.json` (Nov 21) is stale v1 pointing at Python `verify-candidate.py` and `/mnt/data/forge-homelab/ci-results`.
2. `/usr/local/libexec/forge-native-ci-check` (Nov 28, `b14f873a`) `--describe-policy` still emits Python `unittest` for `phase[1]` (`script-tests`).
3. `/etc/sudoers.d/` has only `forge-portal-release` and `lrocha` — no service-account sudoers drop-in yet if `forge-native-ci-check` is invoked via `sudo -n` under a dedicated user.

## Shadow Operation & Rollback

1. Run `forge-ci-service` on loopback port `127.0.0.1:8788` (default non-Jenkins port) alongside any existing Jenkins installation without changing `forge-publication-worker` traffic first.
2. Submit candidate action dispatches to `POST http://127.0.0.1:8788/forge/v1/dispatch` with `Forge-Route: ci.verifier.submit`, `gate_manifest_sha256` (real 64-hex SHA-256 over the closed v4 contract), and compare verdicts with `ci.verifier.shadow_compare`.
3. Inspect read-only build history at `GET http://127.0.0.1:8788/v1/history` (`Accept: application/json` or `text/html`).
4. **Rollback**: stop `forge-ci-service.service` and unmask/start `jenkins.service` — `forge-ci-verifier` and delivery configs remain unmodified.
