use super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessService, StdinPolicy};

const DECLARED: &str = include_str!(
    "../../../../../resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml"
);

fn declared() -> Policy {
    load_policy(DECLARED).expect("declared host firewall policy")
}

fn ops(mem: &MemoryProcessClient) -> ProcessService {
    ProcessService::from_io(mem.clone())
}

fn apply_stdin(mem: &MemoryProcessClient) -> String {
    let request = mem
        .recorded_requests()
        .into_iter()
        .find(|request| request.argv.ends_with(&["-f".into(), "-".into()]))
        .expect("nft -f -");
    match request.stdin {
        StdinPolicy::Bytes(bytes) => String::from_utf8(bytes).expect("utf-8 script"),
        _ => panic!("apply must pass the transaction on stdin"),
    }
}

#[test]
fn configmap_indented_policy_document_still_loads() {
    let body = DECLARED.split_once("policy:\n").expect("policy key").1;
    let indented: String = body
        .lines()
        .map(|line| {
            if line.is_empty() {
                "\n".to_string()
            } else {
                format!("    {line}\n")
            }
        })
        .collect();
    let loaded = load_policy(&indented).expect("indented policy");
    assert_eq!(loaded.table, declared().table);
    loaded.check_lockout().expect("management stays reachable");
}

#[test]
fn declared_policy_accepts_management_and_orders_the_saddr_rule_before_reject() {
    let policy = declared();
    policy
        .check_lockout()
        .expect("declared policy stays reachable");
    let chain = policy
        .table
        .chains
        .iter()
        .find(|chain| chain.hook == "input")
        .expect("input chain");
    let accept_at = chain
        .rules
        .iter()
        .position(|rule| {
            rule.matches.iter().any(|m| matches!(m, Match::IpSaddr(_)))
                && rule.verdict == Verdict::Accept
        })
        .expect("saddr accept");
    let reject_at = chain
        .rules
        .iter()
        .position(|rule| rule.verdict == Verdict::Reject)
        .expect("reject");
    assert!(accept_at < reject_at);
}

#[test]
fn counters_and_handles_alone_are_converged() {
    let policy = declared();
    let json = observed_ruleset_json(std::slice::from_ref(&policy.table), true);
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, json.into_bytes(), Vec::new());
    let proc = ops(&mem);
    let report = reconcile(&proc, &policy).expect("reconcile");
    assert_eq!(report.outcome, Outcome::Converged);
    assert!(report.shadows_removed.is_empty());
    assert_eq!(mem.recorded_requests().len(), 1);
    assert_eq!(
        mem.recorded_requests()[0].argv,
        vec!["/usr/sbin/nft", "--json", "list", "ruleset"]
    );
}

#[test]
fn drift_applies_the_whole_table_in_one_transaction() {
    let policy = declared();
    let mut drifted = policy.table.clone();
    let chain = drifted
        .chains
        .iter_mut()
        .find(|chain| chain.hook == "input")
        .expect("input chain");
    chain
        .rules
        .retain(|rule| !rule.matches.iter().any(|m| matches!(m, Match::IpSaddr(_))));
    let json = observed_ruleset_json(std::slice::from_ref(&drifted), false);
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, json.into_bytes(), Vec::new());
    mem.push_exit(0, Vec::new(), Vec::new());
    let proc = ops(&mem);
    let report = reconcile(&proc, &policy).expect("reconcile");
    assert_eq!(report.outcome, Outcome::Applied);
    assert_eq!(mem.recorded_requests().len(), 2);
    let script = apply_stdin(&mem);
    assert!(script.contains(&format!(
        "add table {} {}",
        policy.table.family, policy.table.name
    )));
    assert!(script.contains(&format!(
        "flush table {} {}",
        policy.table.family, policy.table.name
    )));
    assert!(script.contains(policy.ruleset.trim()));
    let accept = policy
        .ruleset
        .lines()
        .find(|line| line.contains("saddr"))
        .expect("accept line");
    let reject = policy
        .ruleset
        .lines()
        .find(|line| line.contains("reject"))
        .expect("reject line");
    let accept_at = script.find(accept.trim()).expect("accept copied");
    let reject_at = script.find(reject.trim()).expect("reject copied");
    assert!(accept_at < reject_at);
    assert_eq!(
        script.matches("nft").count(),
        0,
        "the transaction is ruleset text, not a sequence of nft invocations"
    );
}

#[test]
fn self_lockout_refuses_before_any_nft_call() {
    let mut policy = declared();
    let chain = policy
        .table
        .chains
        .iter_mut()
        .find(|chain| chain.hook == "input")
        .expect("input chain");
    let reject = chain
        .rules
        .iter()
        .find(|rule| rule.verdict == Verdict::Reject)
        .cloned()
        .expect("reject");
    chain.rules.insert(0, reject);
    let mem = MemoryProcessClient::new();
    let proc = ops(&mem);
    let err = reconcile(&proc, &policy).expect_err("lockout");
    assert!(matches!(err, HostFirewallError::SelfLockout { .. }));
    assert!(err.to_string().contains("self-lockout"));
    assert!(mem.recorded_requests().is_empty());
}

#[test]
fn shadow_tables_are_deleted_and_k3s_tables_stay() {
    let policy = declared();
    let mut other_family = policy.table.clone();
    other_family.family = "ip".into();
    let mut stale = policy.table.clone();
    stale.name = format!("{}_stale", policy.table.name);
    let mut proxy = TableModel::bare("ip", "kube-proxy");
    proxy.chains = policy.table.chains.clone();
    let flannel = TableModel::bare("inet", "flannel");
    let json = observed_ruleset_json(
        &[
            policy.table.clone(),
            other_family.clone(),
            stale.clone(),
            proxy,
            flannel,
        ],
        true,
    );
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, json.into_bytes(), Vec::new());
    mem.push_exit(0, Vec::new(), Vec::new());
    let proc = ops(&mem);
    let report = reconcile(&proc, &policy).expect("reconcile");
    assert_eq!(report.outcome, Outcome::Applied);
    let script = apply_stdin(&mem);
    assert!(script.contains(&format!(
        "delete table {} {}",
        other_family.family, other_family.name
    )));
    assert!(script.contains(&format!("delete table {} {}", stale.family, stale.name)));
    assert!(!script.contains("kube-proxy"));
    assert!(!script.contains("flannel"));
    assert!(!script.contains("flush table"));
}

#[test]
fn base_chain_priority_or_hook_change_deletes_table_first_in_one_atomic_transaction() {
    let policy = declared();
    let mut live_priority_drift = policy.table.clone();
    let chain = live_priority_drift
        .chains
        .iter_mut()
        .find(|chain| chain.hook == "input")
        .expect("input chain");
    assert_ne!(chain.priority, -5);
    chain.priority = -5;

    let json = observed_ruleset_json(std::slice::from_ref(&live_priority_drift), true);
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, json.into_bytes(), Vec::new());
    mem.push_exit(0, Vec::new(), Vec::new());
    let proc = ops(&mem);
    let report = reconcile(&proc, &policy).expect("reconcile priority change");
    assert_eq!(report.outcome, Outcome::Applied);
    assert!(report.shadows_removed.is_empty());
    assert_eq!(mem.recorded_requests().len(), 2);

    let script = apply_stdin(&mem);
    let delete_stmt = format!("delete table {} {}", policy.table.family, policy.table.name);
    let delete_at = script
        .find(&delete_stmt)
        .expect("must delete table before redefining base chain at a new priority");
    let ruleset_at = script
        .find(policy.ruleset.trim())
        .expect("declared ruleset must follow delete table");
    assert!(delete_at < ruleset_at);
    assert!(
        !script.contains(&format!(
            "flush table {} {}",
            policy.table.family, policy.table.name
        )),
        "priority change must not use flush table (causes EOPNOTSUPP): {script}"
    );
    assert!(
        !script.contains(&format!(
            "add table {} {}",
            policy.table.family, policy.table.name
        )),
        "delete-first replace recreates the table cleanly via the declared ruleset: {script}"
    );

    // Changing hook also triggers delete-first.
    let mut live_hook_drift = policy.table.clone();
    live_hook_drift.chains[0].hook = "prerouting".into();
    let hook_json = observed_ruleset_json(std::slice::from_ref(&live_hook_drift), false);
    let hook_mem = MemoryProcessClient::new();
    hook_mem.push_exit(0, hook_json.into_bytes(), Vec::new());
    hook_mem.push_exit(0, Vec::new(), Vec::new());
    let hook_report = reconcile(&ops(&hook_mem), &policy).expect("reconcile hook change");
    assert_eq!(hook_report.outcome, Outcome::Applied);
    let hook_script = apply_stdin(&hook_mem);
    assert!(hook_script.starts_with(&delete_stmt));
    assert!(!hook_script.contains("flush table"));
}
