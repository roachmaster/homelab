//! Counter-blind nftables JSON diff, shadow-table detection, and one transaction.

use super::model::{ChainModel, Match, RuleModel, TableModel, Verdict};
use super::HostFirewallError;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const K3S_OWNED_FRAGMENTS: &[&str] = &[
    "kube-proxy",
    "flannel",
    "cni",
    "calico",
    "weave",
    "cilium",
    "kube-router",
    "kindnet",
];

const K3S_BASE_TABLES: &[&str] = &["filter", "nat", "mangle", "raw", "security"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ruleset {
    pub tables: Vec<TableModel>,
}

pub(crate) fn parse_nft_json(text: &str) -> Result<Ruleset, HostFirewallError> {
    let doc: Value = serde_json::from_str(text).map_err(|e| HostFirewallError::Nft {
        action: "list".to_string(),
        detail: format!("invalid JSON: {e}"),
    })?;
    let items = doc
        .get("nftables")
        .and_then(Value::as_array)
        .ok_or_else(|| HostFirewallError::Nft {
            action: "list".to_string(),
            detail: "expected an nftables JSON array".into(),
        })?;
    let mut tables: Vec<TableModel> = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.contains_key("metainfo") || obj.contains_key("counter") {
            continue;
        }
        if let Some(table) = obj.get("table") {
            tables.push(TableModel::bare(
                json_str(table, "family")?,
                json_str(table, "name")?,
            ));
            continue;
        }
        if let Some(chain) = obj.get("chain") {
            let family = json_str(chain, "family")?;
            let table_name = json_str(chain, "table")?;
            let model = chain_from_json(chain)?;
            table_mut(&mut tables, &family, &table_name)?
                .chains
                .push(model);
            continue;
        }
        if let Some(rule) = obj.get("rule") {
            let family = json_str(rule, "family")?;
            let table_name = json_str(rule, "table")?;
            let chain_name = json_str(rule, "chain")?;
            let model = rule_from_json(rule)?;
            let table = table_mut(&mut tables, &family, &table_name)?;
            let chain = table
                .chains
                .iter_mut()
                .find(|chain| chain.name == chain_name)
                .ok_or_else(|| HostFirewallError::Nft {
                    action: "list".to_string(),
                    detail: format!(
                        "rule references missing chain {family} {table_name} {chain_name}"
                    ),
                })?;
            chain.rules.push(model);
        }
    }
    Ok(Ruleset { tables })
}

pub(crate) fn shadow_tables(live: &Ruleset, declared: &TableModel) -> Vec<TableModel> {
    live.tables
        .iter()
        .filter(|table| is_shadow(table, declared))
        .cloned()
        .collect()
}

pub(crate) fn table_drifted(live: &Ruleset, declared: &TableModel) -> bool {
    !live.tables.iter().any(|table| table == declared)
}

/// True when the declared table already exists live with a chain whose
/// netfilter base-chain header (`type`, `hook`, `priority`) differs from the
/// declaration, or with a stale chain absent from the declaration.
///
/// Linux netfilter returns `EOPNOTSUPP` ("Operation not supported") if a
/// transaction tries to alter an existing base chain's type/hook/priority via
/// `flush table` + redefine; deleting and redefining the table inside the same
/// atomic `nft -f -` transaction recreates the base chains cleanly.
pub(crate) fn base_chains_incompatible(live: &Ruleset, declared: &TableModel) -> bool {
    let Some(existing) = live
        .tables
        .iter()
        .find(|table| table.family == declared.family && table.name == declared.name)
    else {
        return false;
    };
    existing.chains.iter().any(|live_chain| {
        match declared
            .chains
            .iter()
            .find(|decl_chain| decl_chain.name == live_chain.name)
        {
            Some(decl_chain) => {
                live_chain.kind != decl_chain.kind
                    || live_chain.hook != decl_chain.hook
                    || live_chain.priority != decl_chain.priority
            }
            None => true,
        }
    })
}

pub(crate) fn transaction_script(
    ruleset: &str,
    declared: &TableModel,
    shadows: &[TableModel],
    replace: bool,
    delete_declared_first: bool,
) -> String {
    let mut script = String::new();
    for shadow in shadows {
        script.push_str(&format!("delete table {} {}\n", shadow.family, shadow.name));
    }
    if replace {
        if delete_declared_first {
            script.push_str(&format!(
                "delete table {} {}\n",
                declared.family, declared.name
            ));
        } else {
            script.push_str(&format!(
                "add table {} {}\nflush table {} {}\n",
                declared.family, declared.name, declared.family, declared.name
            ));
        }
        script.push_str(ruleset.trim());
        script.push('\n');
    }
    script
}

/// Encode tables in the `nft --json list ruleset` shape.
///
/// `with_counters` adds handles and counter expressions. A counter-blind diff
/// treats that document as equal to the same tables without them.
pub fn observed_ruleset_json(tables: &[TableModel], with_counters: bool) -> String {
    let mut items = vec![json!({
        "metainfo": {"version": "0", "json_schema_version": 1}
    })];
    for (table_index, table) in tables.iter().enumerate() {
        let mut table_obj = Map::new();
        table_obj.insert("family".into(), json!(table.family));
        table_obj.insert("name".into(), json!(table.name));
        if with_counters {
            table_obj.insert("handle".into(), json!(table_index + 1));
        }
        items.push(json!({"table": Value::Object(table_obj)}));
        for (chain_index, chain) in table.chains.iter().enumerate() {
            let mut chain_obj = Map::new();
            chain_obj.insert("family".into(), json!(table.family));
            chain_obj.insert("table".into(), json!(table.name));
            chain_obj.insert("name".into(), json!(chain.name));
            chain_obj.insert("type".into(), json!(chain.kind));
            chain_obj.insert("hook".into(), json!(chain.hook));
            chain_obj.insert("prio".into(), json!(chain.priority));
            chain_obj.insert("policy".into(), json!(chain.policy));
            if with_counters {
                chain_obj.insert("handle".into(), json!(chain_index + 1));
            }
            items.push(json!({"chain": Value::Object(chain_obj)}));
            for (rule_index, rule) in chain.rules.iter().enumerate() {
                let mut expr = Vec::new();
                for m in &rule.matches {
                    expr.push(match_json(m));
                }
                if with_counters {
                    expr.push(
                        json!({"counter": {"packets": rule_index + 3, "bytes": rule_index + 30}}),
                    );
                }
                expr.push(verdict_json(&rule.verdict));
                let mut rule_obj = Map::new();
                rule_obj.insert("family".into(), json!(table.family));
                rule_obj.insert("table".into(), json!(table.name));
                rule_obj.insert("chain".into(), json!(chain.name));
                rule_obj.insert("expr".into(), Value::Array(expr));
                if with_counters {
                    rule_obj.insert("handle".into(), json!(rule_index + 1));
                }
                items.push(json!({"rule": Value::Object(rule_obj)}));
            }
        }
    }
    serde_json::to_string(&json!({"nftables": items})).unwrap_or_else(|_| "{}".into())
}

fn is_shadow(table: &TableModel, declared: &TableModel) -> bool {
    if table.family != "ip" && table.family != "inet" {
        return false;
    }
    if table.family == declared.family && table.name == declared.name {
        return false;
    }
    if k3s_owned(&table.name) {
        return false;
    }
    let variant = table.name.starts_with(&format!("{}_", declared.name))
        || table.name.starts_with(&format!("{}-", declared.name));
    table.name == declared.name
        || variant
        || same_rules(table, declared)
        || conflicts(table, declared)
}

fn k3s_owned(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    K3S_OWNED_FRAGMENTS
        .iter()
        .any(|fragment| lowered.contains(fragment))
        || K3S_BASE_TABLES.contains(&lowered.as_str())
}

fn same_rules(table: &TableModel, declared: &TableModel) -> bool {
    table.chains == declared.chains
}

fn conflicts(table: &TableModel, declared: &TableModel) -> bool {
    let governed = declared.governed_dports();
    if governed.is_empty() {
        return false;
    }
    table.chains.iter().any(|chain| {
        chain.rules.iter().any(|rule| {
            matches!(rule.verdict, Verdict::Reject | Verdict::Drop)
                && rule.matches.iter().any(|m| match m {
                    Match::TcpDport(ports) => ports.iter().any(|port| governed.contains(port)),
                    _ => false,
                })
        })
    })
}

fn table_mut<'a>(
    tables: &'a mut [TableModel],
    family: &str,
    name: &str,
) -> Result<&'a mut TableModel, HostFirewallError> {
    tables
        .iter_mut()
        .find(|table| table.family == family && table.name == name)
        .ok_or_else(|| HostFirewallError::Nft {
            action: "list".to_string(),
            detail: format!("missing table {family} {name}"),
        })
}

fn chain_from_json(chain: &Value) -> Result<ChainModel, HostFirewallError> {
    Ok(ChainModel {
        name: json_str(chain, "name")?,
        kind: json_str(chain, "type").unwrap_or_default(),
        hook: json_str(chain, "hook").unwrap_or_default(),
        priority: json_i64(chain, "prio").unwrap_or(0),
        policy: json_str(chain, "policy").unwrap_or_else(|_| "accept".into()),
        rules: Vec::new(),
    })
}

fn rule_from_json(rule: &Value) -> Result<RuleModel, HostFirewallError> {
    let expr =
        rule.get("expr")
            .and_then(Value::as_array)
            .ok_or_else(|| HostFirewallError::Nft {
                action: "list".to_string(),
                detail: "rule is missing expr".into(),
            })?;
    let mut matches = Vec::new();
    let mut verdict = None;
    for element in expr {
        let Some(obj) = element.as_object() else {
            continue;
        };
        if obj.contains_key("counter") || obj.contains_key("comment") {
            continue;
        }
        if let Some(match_obj) = obj.get("match") {
            if let Some(parsed) = match_from_json(match_obj) {
                matches.push(parsed);
            }
            continue;
        }
        if obj.contains_key("accept") {
            verdict = Some(Verdict::Accept);
        } else if obj.contains_key("drop") {
            verdict = Some(Verdict::Drop);
        } else if obj.contains_key("reject") {
            verdict = Some(Verdict::Reject);
        } else if obj.contains_key("return") {
            verdict = Some(Verdict::Return);
        } else {
            matches.push(Match::Opaque(element.to_string()));
        }
    }
    Ok(RuleModel {
        matches,
        verdict: verdict.unwrap_or(Verdict::Opaque("missing".into())),
    })
}

fn match_from_json(value: &Value) -> Option<Match> {
    let op = value.get("op").and_then(Value::as_str).unwrap_or("");
    let left = value.get("left")?;
    let right = value.get("right")?;
    if let Some(meta) = left.get("meta") {
        if meta.get("key").and_then(Value::as_str) == Some("iifname")
            || meta.get("key").and_then(Value::as_str) == Some("iif")
        {
            return match op {
                "==" => Some(Match::IifnameEq(scalar_string(right))),
                "!=" => Some(Match::IifnameNe(string_set(right))),
                _ => Some(Match::Opaque(value.to_string())),
            };
        }
        if meta.get("key").and_then(Value::as_str) == Some("l4proto") {
            return None;
        }
    }
    if let Some(payload) = left.get("payload") {
        let protocol = payload
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or("");
        let field = payload.get("field").and_then(Value::as_str).unwrap_or("");
        if protocol == "ip" && field == "saddr" && op == "==" {
            return Some(Match::IpSaddr(scalar_string(right)));
        }
        if protocol == "tcp" && field == "dport" && op == "==" {
            return Some(Match::TcpDport(port_set(right)));
        }
    }
    Some(Match::Opaque(value.to_string()))
}

fn scalar_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

fn string_set(value: &Value) -> BTreeSet<String> {
    set_values(value)
        .into_iter()
        .map(|item| scalar_string(&item))
        .collect()
}

fn port_set(value: &Value) -> BTreeSet<u16> {
    set_values(value)
        .into_iter()
        .filter_map(|item| match item {
            Value::Number(number) => number.as_u64().and_then(|n| u16::try_from(n).ok()),
            Value::String(text) => text.parse().ok(),
            _ => None,
        })
        .collect()
}

fn set_values(value: &Value) -> Vec<Value> {
    if let Some(set) = value.get("set").and_then(Value::as_array) {
        return set.clone();
    }
    vec![value.clone()]
}

fn json_str(value: &Value, key: &str) -> Result<String, HostFirewallError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| HostFirewallError::Nft {
            action: "list".to_string(),
            detail: format!("missing string field `{key}`"),
        })
}

fn json_i64(value: &Value, key: &str) -> Result<i64, HostFirewallError> {
    value
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| HostFirewallError::Nft {
            action: "list".to_string(),
            detail: format!("missing integer field `{key}`"),
        })
}

fn match_json(m: &Match) -> Value {
    match m {
        Match::IifnameEq(name) => json!({
            "match": {
                "op": "==",
                "left": {"meta": {"key": "iifname"}},
                "right": name
            }
        }),
        Match::IifnameNe(names) => json!({
            "match": {
                "op": "!=",
                "left": {"meta": {"key": "iifname"}},
                "right": {"set": names.iter().cloned().collect::<Vec<_>>()}
            }
        }),
        Match::IpSaddr(addr) => json!({
            "match": {
                "op": "==",
                "left": {"payload": {"protocol": "ip", "field": "saddr"}},
                "right": addr
            }
        }),
        Match::TcpDport(ports) => {
            let values: Vec<u16> = ports.iter().copied().collect();
            let right = if values.len() == 1 {
                json!(values[0])
            } else {
                json!({"set": values})
            };
            json!({
                "match": {
                    "op": "==",
                    "left": {"payload": {"protocol": "tcp", "field": "dport"}},
                    "right": right
                }
            })
        }
        Match::Opaque(text) => serde_json::from_str(text).unwrap_or_else(|_| json!(text)),
    }
}

fn verdict_json(verdict: &Verdict) -> Value {
    match verdict {
        Verdict::Accept => json!({"accept": null}),
        Verdict::Drop => json!({"drop": null}),
        Verdict::Reject => json!({"reject": {"type": "tcp rst"}}),
        Verdict::Return => json!({"return": null}),
        Verdict::Opaque(text) => json!({"unknown": text}),
    }
}
