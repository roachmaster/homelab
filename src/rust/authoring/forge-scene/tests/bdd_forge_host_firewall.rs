//! Layer 3 voice-checked BDD for the forge_k3s host firewall reconciler.

use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessService, StdinPolicy};
use forge_k8s::host_firewall::{
    load_policy, observed_ruleset_json, reconcile, HostFirewallError, Match, Outcome, Policy,
    TableModel, Verdict,
};
use forge_scene::bdd::{ensure, verify, Steps};

const FEATURE: &str = include_str!("../features/forge_host_firewall.feature");
const DECLARED: &str = include_str!(
    "../../../../resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml"
);

#[derive(Default)]
struct World {
    policy: Option<Policy>,
    live: Vec<TableModel>,
    report: Option<forge_k8s::host_firewall::ReconcileReport>,
    error: Option<HostFirewallError>,
    requests: Vec<forge_clients::process::ProcessRequest>,
}

fn declared_policy() -> Policy {
    load_policy(DECLARED).expect("declared policy")
}

fn run_reconcile(world: &mut World) {
    let policy = world.policy.clone().expect("policy");
    let mem = MemoryProcessClient::new();
    if world.error.is_none() {
        let json = observed_ruleset_json(&world.live, true);
        mem.push_exit(0, json.into_bytes(), Vec::new());
        mem.push_exit(0, Vec::new(), Vec::new());
    }
    let proc = ProcessService::from_io(mem.clone());
    match reconcile(&proc, &policy) {
        Ok(report) => world.report = Some(report),
        Err(err) => world.error = Some(err),
    }
    world.requests = mem.recorded_requests();
}

fn apply_script(world: &World) -> String {
    let request = world
        .requests
        .iter()
        .find(|request| request.argv.ends_with(&["-f".into(), "-".into()]))
        .expect("nft -f -");
    match &request.stdin {
        StdinPolicy::Bytes(bytes) => String::from_utf8(bytes.clone()).expect("utf-8 script"),
        _ => panic!("transaction stdin"),
    }
}

#[test]
fn host_firewall_reconciler_scenarios() {
    let steps = Steps::new()
        .given(
            "the host firewall reconciler can read the declared forge_k3s policy",
            |world: &mut World, _| {
                let policy = declared_policy();
                world.live = vec![policy.table.clone()];
                world.policy = Some(policy);
                Ok(())
            },
        )
        .given(
            "nftables can report that table with counters and handles",
            |world: &mut World, _| {
                ensure(
                    world.live.len() == 1,
                    "the declared table is the live observation",
                )?;
                Ok(())
            },
        )
        .given(
            "nftables can report a forge_k3s table that dropped the declared accept",
            |world: &mut World, _| {
                let policy = world.policy.as_ref().expect("policy");
                let mut drifted = policy.table.clone();
                let chain = drifted
                    .chains
                    .iter_mut()
                    .find(|chain| chain.hook == "input")
                    .expect("input");
                chain
                    .rules
                    .retain(|rule| !rule.matches.iter().any(|m| matches!(m, Match::IpSaddr(_))));
                world.live = vec![drifted];
                Ok(())
            },
        )
        .given(
            "the host firewall reconciler can read a policy that would reject management access",
            |world: &mut World, _| {
                let mut policy = declared_policy();
                let chain = policy
                    .table
                    .chains
                    .iter_mut()
                    .find(|chain| chain.hook == "input")
                    .expect("input");
                let reject = chain
                    .rules
                    .iter()
                    .find(|rule| rule.verdict == Verdict::Reject)
                    .cloned()
                    .expect("reject");
                chain.rules.insert(0, reject);
                world.policy = Some(policy);
                Ok(())
            },
        )
        .given(
            "nftables can report shadow tables beside kube-proxy and flannel tables",
            |world: &mut World, _| {
                let policy = world.policy.as_ref().expect("policy");
                let mut other_family = policy.table.clone();
                other_family.family = "ip".into();
                let mut stale = policy.table.clone();
                stale.name = format!("{}_stale", policy.table.name);
                let mut proxy = TableModel::bare("ip", "kube-proxy");
                proxy.chains = policy.table.chains.clone();
                let flannel = TableModel::bare("inet", "flannel");
                world.live = vec![policy.table.clone(), other_family, stale, proxy, flannel];
                Ok(())
            },
        )
        .given(
            "nftables can report a live forge_k3s table whose input chain has priority -5",
            |world: &mut World, _| {
                let policy = world.policy.as_ref().expect("policy");
                let mut priority_drifted = policy.table.clone();
                let chain = priority_drifted
                    .chains
                    .iter_mut()
                    .find(|chain| chain.hook == "input")
                    .expect("input");
                chain.priority = -5;
                world.live = vec![priority_drifted];
                Ok(())
            },
        )
        .when(
            "the reconciler compares the live ruleset with the declaration",
            |world, _| {
                run_reconcile(world);
                Ok(())
            },
        )
        .when(
            "the reconciler validates the candidate table",
            |world, _| {
                run_reconcile(world);
                Ok(())
            },
        )
        .then(
            "the table stays in place and no ruleset is written",
            |world, _| {
                let report = world.report.as_ref().expect("report");
                ensure(
                    report.outcome == Outcome::Converged,
                    format!("outcome {:?}", report.outcome),
                )?;
                ensure(world.requests.len() == 1, "only the ruleset list was read")?;
                ensure(
                    world
                        .requests
                        .iter()
                        .all(|request| !request.argv.iter().any(|arg| arg == "-f")),
                    "a counter-only difference must not apply",
                )?;
                Ok(())
            },
        )
        .then(
            "one nft transaction installs the whole declared table",
            |world, _| {
                let report = world.report.as_ref().expect("report");
                ensure(
                    report.outcome == Outcome::Applied,
                    format!("outcome {:?}", report.outcome),
                )?;
                ensure(world.requests.len() == 2, "list plus one apply")?;
                let script = apply_script(world);
                let policy = world.policy.as_ref().expect("policy");
                ensure(
                    script.contains(policy.ruleset.trim()),
                    "the transaction carries the whole declared table",
                )?;
                let accept = policy
                    .ruleset
                    .lines()
                    .find(|line| line.contains("saddr"))
                    .expect("accept")
                    .trim();
                let reject = policy
                    .ruleset
                    .lines()
                    .find(|line| line.contains("reject"))
                    .expect("reject")
                    .trim();
                let accept_at = script.find(accept).expect("accept present");
                let reject_at = script.find(reject).expect("reject present");
                ensure(accept_at < reject_at, "accept stays ahead of reject")?;
                Ok(())
            },
        )
        .then(
            "apply is refused with a self-lockout error and nft is not invoked",
            |world, _| {
                let err = world.error.as_ref().expect("self-lockout");
                ensure(
                    matches!(err, HostFirewallError::SelfLockout { .. }),
                    format!("error {err}"),
                )?;
                ensure(
                    err.to_string().contains("self-lockout"),
                    "named self-lockout error",
                )?;
                ensure(world.requests.is_empty(), "fail closed before nft")?;
                Ok(())
            },
        )
        .then(
            "the shadow tables are deleted and the kube-proxy and flannel tables stay",
            |world, _| {
                let script = apply_script(world);
                let policy = world.policy.as_ref().expect("policy");
                ensure(
                    script.contains(&format!("delete table ip {}", policy.table.name)),
                    "same-name shadow in the ip family is removed",
                )?;
                ensure(
                    script.contains(&format!("delete table inet {}_stale", policy.table.name)),
                    "stale name variant is removed",
                )?;
                ensure(
                    !script.contains("kube-proxy") && !script.contains("flannel"),
                    format!("k3s tables must stay, script was {script}"),
                )?;
                ensure(
                    !script.contains("flush table"),
                    "a converged declared table is not rewritten",
                )?;
                Ok(())
            },
        )
        .then(
            "the transaction deletes the old table before defining the declared table",
            |world, _| {
                let report = world.report.as_ref().expect("report");
                ensure(
                    report.outcome == Outcome::Applied,
                    format!("outcome {:?}", report.outcome),
                )?;
                ensure(world.requests.len() == 2, "list plus one atomic apply")?;
                let script = apply_script(world);
                let policy = world.policy.as_ref().expect("policy");
                let delete_stmt =
                    format!("delete table {} {}", policy.table.family, policy.table.name);
                let delete_at = script
                    .find(&delete_stmt)
                    .ok_or_else(|| format!("missing `{delete_stmt}` in script: {script}"))?;
                let ruleset_at = script
                    .find(policy.ruleset.trim())
                    .ok_or_else(|| format!("missing declared ruleset in script: {script}"))?;
                ensure(
                    delete_at < ruleset_at,
                    "delete table must precede the declared ruleset",
                )?;
                ensure(
                    !script.contains("flush table"),
                    "priority replacement must delete-first instead of flush table",
                )?;
                Ok(())
            },
        );
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 5);
}
