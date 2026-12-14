# Stager restart-dispatch egress

- Base `origin/main` at `74863c264a971a36ac1a40a731a62e04a1cc74ba` (PR #212).
- Verified source tree, before adding this record, `7d3dd5168fa9431b2f6fedb234db9ebf3ed01c64`.
- The shared runner rule uses each stager's existing numeric IPv4 dispatch origin for its host CIDR and TCP port. Guardian, GitHub Observer and GitHub Ingress retain their configured runner CIDR lists and ports. Portal, MCP, Source Agent and PG Proxy were tested with explicit stager opt-in and a different runner endpoint. Their checked-in overlays leave the stager disabled.

## Fail-first

The new contract failed against the original chart. The final compiled contract was also run against the original chart in the isolated checkout and returned exit 101. Relevant output:

```text
test mission_control_stagers_can_reach_jetstream_and_runner_dispatch ... FAILED
forge-event-relay.yaml (forge-event-relay-runtime): missing runner-dispatch egress rule (192.168.4.162/32 TCP 18083)
forge-ci.yaml (forge-ci-planner-runtime): missing runner-dispatch egress rule (192.168.4.162/32 TCP 18083)
test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out
```

The four opt-in cases also reported both missing egress rules on the original chart.

## Post-fix

Commands ran from `src/rust/infrastructure` with Cargo 1.97.1 and Helm 4.3.2.

| Command | Result |
| --- | --- |
| `cargo test -p forge-k8s --test ci_planner_stager_egress_contract --test iac_alignment_contract` | Stager contract 3 passed and IaC alignment 2 passed. Zero failures and zero ignored. |
| `cargo test -p forge-k8s --no-fail-fast` | 210 passed, 0 failed, 21 ignored by the default suite, 0 filtered out across 45 test summaries. |
| `git diff --cached --check` | Passed. |

The restored candidate chart also passed all three tests in the exact contract binary used for the baseline check. The suite emitted existing Rust warnings. Verification covered local chart rendering and tests. It did not exercise cluster traffic or perform a rollout.

## Mission-control overlay comparison

Compared `helm template <release> <chart> -n <namespace> -f <overlay>` before and after using the same inputs. A second baseline render identified nondeterministic generated Secret fields, which were normalized by field for comparison. The Codex coverage render used the base revision as its required source pin. The PostgreSQL archive matched the repository lock digest.

| Overlay | Rendered change |
| --- | --- |
| forge-agy-coverage.yaml | Byte-identical |
| forge-agy-proxy-smoke.yaml | Byte-identical |
| forge-base.yaml | Byte-identical |
| forge-branch-guardian.yaml | Byte-identical, including the full runtime NetworkPolicy |
| forge-cargo-target-gc.yaml | Byte-identical |
| forge-ci.yaml | Added one runtime egress rule to 192.168.4.162/32 TCP 18083, with 2 generated Secret fields normalized |
| forge-codex-coverage.yaml | Byte-identical |
| forge-codex-proxy-smoke.yaml | Byte-identical |
| forge-codex-workbench.yaml | Byte-identical |
| forge-event-relay.yaml | Added one runtime egress rule to 192.168.4.162/32 TCP 18083 |
| forge-github-ingress.yaml | Identical after normalizing 3 generated Secret fields |
| forge-github-observer.yaml | Byte-identical, including its existing runner egress rule |
| forge-grok-coverage.yaml | Byte-identical |
| forge-grok-proxy-smoke.yaml | Byte-identical |
| forge-host-firewall.yaml | Byte-identical |
| forge-image-gc.yaml | Byte-identical |
| forge-jetstream-streams.yaml | Byte-identical JetStream command input |
| forge-jetstream.yaml | Identical after normalizing 21 generated Secret fields |
| forge-mac-egress.yaml | Byte-identical |
| forge-mcp.yaml | Byte-identical |
| forge-muse-proxy-smoke.yaml | Byte-identical |
| forge-muse-workbench.yaml | Byte-identical |
| forge-owned-release-claims.yaml | Byte-identical |
| forge-pg-proxy.yaml | Identical after normalizing 1 generated Secret field |
| forge-pod-gc.yaml | Byte-identical |
| forge-portal.yaml | Byte-identical |
| forge-release-orchestrator.yaml | Byte-identical |
| forge-release-ref-access.yaml | Byte-identical SQL workflow input |
| forge-source-agent.yaml | Byte-identical |
| forge-workspace-supervisor.yaml | Byte-identical |
| mcp-postgres.yaml | Identical after normalizing 2 generated Secret fields |
| postgres-manager.yaml | Identical after normalizing 3 generated Secret fields |
| postgres16.yaml | Identical after normalizing 2 generated Secret fields |

The job's external Cargo target directory and checkout-local Cargo build output were removed before this record was written. The shared Cargo registry cache was retained.

Verdict: PASS
